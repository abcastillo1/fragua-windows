//! Import saved passwords from Brave / Chrome (their own `Login Data` databases, decrypted with
//! the "… Safe Storage" key they keep in the Keychain: macOS asks once to allow it) or from a
//! CSV export (Chrome, Brave, Apple Passwords, 1Password, Bitwarden…).
//!
//! Logins already in the vault (same site and username) are skipped, never overwritten.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use anyhow::{Context, Result, bail};

use super::vault::{self, Entry};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Browser {
    Brave,
    Chrome,
}

impl Browser {
    pub fn label(self) -> &'static str {
        match self {
            Browser::Brave => "Brave",
            Browser::Chrome => "Chrome",
        }
    }

    pub(crate) fn dir(self) -> PathBuf {
        let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
        let base = home.join("Library/Application Support");
        match self {
            Browser::Brave => base.join("BraveSoftware/Brave-Browser"),
            Browser::Chrome => base.join("Google/Chrome"),
        }
    }

    fn keychain_service(self) -> &'static str {
        match self {
            Browser::Brave => "Brave Safe Storage",
            Browser::Chrome => "Chrome Safe Storage",
        }
    }
}

/// What an import did.
#[derive(Clone, Debug, Default)]
pub struct Report {
    pub added: usize,
    pub skipped: usize,
    pub failed: usize,
}

impl Report {
    pub fn summary(&self, from: &str) -> String {
        let mut s = format!("{from}: {} importada{}", self.added, if self.added == 1 { "" } else { "s" });
        if self.skipped > 0 {
            s.push_str(&format!(", {} ya estaba{}", self.skipped, if self.skipped == 1 { "" } else { "n" }));
        }
        if self.failed > 0 {
            s.push_str(&format!(", {} no se pudo leer", self.failed));
        }
        s
    }
}

struct Login {
    url: String,
    username: String,
    password: String,
    title: String,
    notes: String,
}

/// Add `logins` to the vault, skipping ones already there.
fn add(logins: Vec<Login>, mut report: Report) -> Result<Report> {
    let mut known: HashSet<(String, String)> = HashSet::new();
    for e in vault::load() {
        for s in &e.sites {
            known.insert((vault::registrable(s), e.username.to_lowercase()));
        }
    }
    let mut items = Vec::new();
    for l in logins {
        let host = vault::host_of(&l.url);
        // Skip android:// and other non-web logins, and empty passwords.
        if host.is_empty() || l.password.is_empty() || (l.url.contains("://") && !l.url.starts_with("http")) {
            continue;
        }
        let key = (vault::registrable(&host), l.username.to_lowercase());
        if !known.insert(key) {
            report.skipped += 1;
            continue;
        }
        let title = if l.title.trim().is_empty() || l.title.contains("://") { vault::registrable(&host) } else { l.title.trim().to_string() };
        items.push((Entry { title, username: l.username, sites: vec![host], notes: l.notes, ..Default::default() }, l.password));
    }
    report.added = vault::insert_many(items)?;
    Ok(report)
}

// ---- Brave / Chrome ----------------------------------------------------------------------------

pub(crate) fn safe_storage_key(b: Browser) -> Result<[u8; 16]> {
    let out = crate::sys::command("/usr/bin/security").args(["find-generic-password", "-w", "-s", b.keychain_service()]).stdin(Stdio::null()).output().context("No se pudo ejecutar security")?;
    if !out.status.success() {
        bail!("No se pudo leer “{}” del Llavero (¿lo rechazaste?)", b.keychain_service());
    }
    let pass = String::from_utf8_lossy(&out.stdout).trim().to_string();
    Ok(pbkdf2_sha1(pass.as_bytes(), b"saltysalt", 1003))
}

fn hmac_sha1(key: &[u8], msg: &[u8]) -> [u8; 20] {
    let mut k = if key.len() > 64 { sha1_smol::Sha1::from(key).digest().bytes().to_vec() } else { key.to_vec() };
    k.resize(64, 0);
    let mut inner: Vec<u8> = k.iter().map(|b| b ^ 0x36).collect();
    inner.extend_from_slice(msg);
    let mut outer: Vec<u8> = k.iter().map(|b| b ^ 0x5c).collect();
    outer.extend_from_slice(&sha1_smol::Sha1::from(&inner).digest().bytes());
    sha1_smol::Sha1::from(&outer).digest().bytes()
}

/// PBKDF2-HMAC-SHA1, one block (16-byte key).
fn pbkdf2_sha1(pass: &[u8], salt: &[u8], rounds: u32) -> [u8; 16] {
    let mut msg = salt.to_vec();
    msg.extend_from_slice(&1u32.to_be_bytes());
    let mut u = hmac_sha1(pass, &msg);
    let mut t = u;
    for _ in 1..rounds {
        u = hmac_sha1(pass, &u);
        for (a, b) in t.iter_mut().zip(u.iter()) {
            *a ^= b;
        }
    }
    let mut key = [0u8; 16];
    key.copy_from_slice(&t[..16]);
    key
}

fn decrypt(key: &[u8; 16], blob: &[u8]) -> Option<String> {
    use aes::cipher::{BlockDecryptMut, KeyIvInit, block_padding::Pkcs7};
    let data = blob.strip_prefix(b"v10").or_else(|| blob.strip_prefix(b"v11"))?;
    let mut buf = data.to_vec();
    let iv = [b' '; 16];
    let plain = cbc::Decryptor::<aes::Aes128>::new(key.into(), &iv.into()).decrypt_padded_mut::<Pkcs7>(&mut buf).ok()?;
    // Newer databases put a 32-byte hash of the site before the value.
    match std::str::from_utf8(plain) {
        Ok(s) if !s.chars().any(|c| c.is_control()) => Some(s.to_string()),
        _ if plain.len() > 32 => std::str::from_utf8(&plain[32..]).ok().map(str::to_string),
        _ => None,
    }
}

/// Profile folders with a `Login Data` database.
fn login_dbs(b: Browser) -> Vec<PathBuf> {
    let Ok(rd) = std::fs::read_dir(b.dir()) else { return Vec::new() };
    let mut v: Vec<PathBuf> = rd.flatten().map(|e| e.path().join("Login Data")).filter(|p| p.is_file()).collect();
    v.sort();
    v
}

pub fn browser_installed(b: Browser) -> bool {
    !login_dbs(b).is_empty()
}

fn read_db(db: &Path, key: &[u8; 16], report: &mut Report) -> Result<Vec<Login>> {
    // The browser keeps the file open: read a copy.
    let tmp = std::env::temp_dir().join(format!("fragua-logins-{}-{}.db", std::process::id(), vault::now()));
    std::fs::copy(db, &tmp).with_context(|| format!("No se pudo leer {}", db.display()))?;
    let result = (|| -> Result<Vec<Login>> {
        let conn = rusqlite::Connection::open_with_flags(&tmp, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        let mut stmt = conn.prepare("SELECT origin_url, username_value, password_value FROM logins WHERE blacklisted_by_user = 0")?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, Vec<u8>>(2)?)))?;
        let mut out = Vec::new();
        for row in rows.flatten() {
            let (url, username, blob) = row;
            if blob.is_empty() {
                continue;
            }
            match decrypt(key, &blob) {
                Some(password) => out.push(Login { url, username, password, title: String::new(), notes: String::new() }),
                None => report.failed += 1,
            }
        }
        Ok(out)
    })();
    let _ = std::fs::remove_file(&tmp);
    result
}

/// Import every profile of `b`. Blocking (Keychain prompt, file reads): run it off the main
/// thread.
pub fn from_browser(b: Browser) -> Result<Report> {
    let dbs = login_dbs(b);
    if dbs.is_empty() {
        bail!("No encontré contraseñas guardadas de {} en este Mac", b.label());
    }
    let key = safe_storage_key(b)?;
    let mut report = Report::default();
    let mut logins = Vec::new();
    for db in dbs {
        logins.extend(read_db(&db, &key, &mut report)?);
    }
    add(logins, report)
}

// ---- CSV -----------------------------------------------------------------------------------------

fn parse_csv(text: &str) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    let mut chars = text.trim_start_matches('\u{feff}').chars().peekable();
    while let Some(c) = chars.next() {
        match (c, quoted) {
            ('"', true) if chars.peek() == Some(&'"') => {
                field.push('"');
                chars.next();
            }
            ('"', true) => quoted = false,
            ('"', false) if field.is_empty() => quoted = true,
            (',', false) => row.push(std::mem::take(&mut field)),
            ('\r', false) => {}
            ('\n', false) => {
                row.push(std::mem::take(&mut field));
                if row.iter().any(|f| !f.is_empty()) {
                    rows.push(std::mem::take(&mut row));
                } else {
                    row.clear();
                }
            }
            (c, _) => field.push(c),
        }
    }
    row.push(field);
    if row.iter().any(|f| !f.is_empty()) {
        rows.push(row);
    }
    rows
}

pub fn from_csv(path: &Path) -> Result<Report> {
    let text = std::fs::read_to_string(path).with_context(|| format!("No se pudo leer {}", path.display()))?;
    let rows = parse_csv(&text);
    let Some((header, body)) = rows.split_first() else { bail!("El CSV está vacío") };
    let h: Vec<String> = header.iter().map(|s| s.trim().to_lowercase()).collect();
    let col = |names: &[&str]| h.iter().position(|c| names.contains(&c.as_str()));
    let url = col(&["url", "website", "login_uri", "web site", "sitio", "origin"]);
    let user = col(&["username", "login_username", "user", "login", "email", "usuario"]);
    let pass = col(&["password", "login_password", "contraseña"]);
    let title = col(&["name", "title", "título"]);
    let notes = col(&["note", "notes", "extra", "notas"]);
    let (Some(url), Some(pass)) = (url, pass) else { bail!("El CSV no tiene columnas url y password") };
    let get = |r: &Vec<String>, i: Option<usize>| i.and_then(|i| r.get(i)).cloned().unwrap_or_default();
    let logins = body.iter().map(|r| Login { url: get(r, Some(url)), username: get(r, user), password: get(r, Some(pass)), title: get(r, title), notes: get(r, notes) }).collect();
    add(logins, Report::default())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csv_with_quotes() {
        let rows = parse_csv("name,url,username,password\n\"a, b\",https://x.com,\"me\",\"p\"\"w\"\n\n");
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[1], vec!["a, b", "https://x.com", "me", "p\"w"]);
    }

    #[test]
    fn chrome_key_derivation_and_decrypt() {
        use aes::cipher::{BlockEncryptMut, KeyIvInit, block_padding::Pkcs7};
        let key = pbkdf2_sha1(b"peanuts", b"saltysalt", 1003);
        let mut buf = *b"secret\0\0\0\0\0\0\0\0\0\0";
        let ct = cbc::Encryptor::<aes::Aes128>::new(&key.into(), &[b' '; 16].into()).encrypt_padded_mut::<Pkcs7>(&mut buf, 6).unwrap().to_vec();
        let mut blob = b"v10".to_vec();
        blob.extend(ct);
        assert_eq!(decrypt(&key, &blob).as_deref(), Some("secret"));
    }
}
