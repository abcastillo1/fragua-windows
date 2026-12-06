//! Remote projects (a folder on a server, opened like a local one; see
//! docs/remote-workspace-plan.md): the open SSH connections, shared by the host picker, the
//! file tree and the editor, and the mapping between tree paths (under the project's local
//! mirror) and server paths.
//!
//! Connections are opened lazily and kept for the session. Everything that talks to the server
//! blocks, so it runs on the background executor.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use ssh_remote::connection::{Auth, ConnectError, Connection};
use workspace_state::{RemoteRoot, SshServer};

static CONNECTIONS: Mutex<Option<HashMap<String, Arc<Connection>>>> = Mutex::new(None);

fn key(server: &SshServer) -> String {
    format!("{}:{}", server.destination(), server.port_or_default())
}

/// The open connection to `server`, if any (and still alive).
pub fn existing(server: &SshServer) -> Option<Arc<Connection>> {
    let mut g = CONNECTIONS.lock().ok()?;
    let map = g.get_or_insert_with(HashMap::new);
    let k = key(server);
    match map.get(&k) {
        Some(c) if c.is_open() => Some(c.clone()),
        Some(_) => {
            map.remove(&k);
            None
        }
        None => None,
    }
}

/// Connect (or reuse). `password`: answer the server's password prompt with it; without one,
/// a server that wants a password gives [`ConnectError::NeedsPassword`]. Blocking.
pub fn connect(server: &SshServer, password: Option<String>) -> Result<Arc<Connection>, ConnectError> {
    if let Some(c) = existing(server) {
        return Ok(c);
    }
    let auth = match &password {
        Some(p) => ssh_remote::askpass::serve(p.clone()).map_err(|e| ConnectError::Other(e.to_string()))?,
        None => Auth::Batch,
    };
    let conn = Arc::new(Connection::open(server, &auth)?);
    if let Ok(mut g) = CONNECTIONS.lock() {
        g.get_or_insert_with(HashMap::new).insert(key(server), conn.clone());
    }
    // Windows: no ControlMaster, so every other ssh (Claude chat, …) is a new login. Keep the
    // password that worked, in memory only, for those (see `auth_for`).
    if cfg!(windows)
        && let Some(p) = password
        && let Ok(mut g) = PASSWORDS.lock()
    {
        g.get_or_insert_with(HashMap::new).insert(key(server), p);
    }
    Ok(conn)
}

/// Windows: passwords that opened a connection this session, by server. In memory only (never
/// on disk, in an environment variable or an argument); handed to each new ssh through the
/// one-shot askpass helper. macOS doesn't need it: ControlMaster reuses the logged-in
/// connection.
static PASSWORDS: Mutex<Option<HashMap<String, String>>> = Mutex::new(None);

/// How a new `ssh` process to `server` logs in: with the session's password on Windows when
/// the server wanted one, else key / agent only (BatchMode).
pub fn auth_for(server: &SshServer) -> Auth {
    let password = PASSWORDS.lock().ok().and_then(|g| g.as_ref().and_then(|m| m.get(&key(server)).cloned()));
    match password {
        Some(p) => ssh_remote::askpass::serve(p).unwrap_or(Auth::Batch),
        None => Auth::Batch,
    }
}

/// Set `env` (a terminal's) so its `ssh` to `server` logs in with the session's password, if
/// there is one; clears a previous, already used askpass token either way.
pub fn set_askpass_env(server: &SshServer, env: &mut HashMap<String, String>) {
    for k in Auth::ENV_KEYS {
        env.remove(k);
    }
    env.extend(auth_for(server).env_vars());
}

/// Connection for a remote project's operation, as an error message when it can't (the user
/// reconnects from the host picker if a password is needed again).
pub fn conn(server: &SshServer) -> Result<Arc<Connection>, String> {
    connect(server, None).map_err(|e| match e {
        ConnectError::NeedsPassword(_) => format!("{}: la conexión se cerró; vuelve a conectar (pide contraseña)", server.name),
        ConnectError::Other(m) => format!("{}: {m}", server.name),
    })
}

/// A tree path of a remote project → the path on the server.
pub fn to_remote(mirror: &Path, remote: &RemoteRoot, local: &Path) -> Option<String> {
    let rel = local.strip_prefix(mirror).ok()?;
    let mut out = remote.path.trim_end_matches('/').to_string();
    for part in rel.components() {
        out.push('/');
        out.push_str(&part.as_os_str().to_string_lossy());
    }
    if out.is_empty() {
        out.push('/');
    }
    Some(out)
}

/// A server path under the project folder → its tree path (links printed by remote tools).
#[allow(dead_code)] // used by the Claude chat integration (claude-chat branch)
pub fn to_local(mirror: &Path, remote: &RemoteRoot, path: &str) -> Option<PathBuf> {
    let base = remote.path.trim_end_matches('/');
    let rel = path.strip_prefix(base)?;
    if !(rel.is_empty() || rel.starts_with('/')) {
        return None;
    }
    let mut p = mirror.to_path_buf();
    for part in rel.split('/').filter(|s| !s.is_empty()) {
        p.push(part);
    }
    Some(p)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_paths_both_ways() {
        let mirror = PathBuf::from("/state/remote/vps-app");
        let r = RemoteRoot { server: SshServer::default(), path: "/home/dev/app/".into() };
        assert_eq!(to_remote(&mirror, &r, &mirror).as_deref(), Some("/home/dev/app"));
        assert_eq!(to_remote(&mirror, &r, &mirror.join("src").join("main.rs")).as_deref(), Some("/home/dev/app/src/main.rs"));
        assert_eq!(to_remote(&mirror, &r, Path::new("/elsewhere/x")), None);
        assert_eq!(to_local(&mirror, &r, "/home/dev/app/src/main.rs"), Some(mirror.join("src").join("main.rs")));
        assert_eq!(to_local(&mirror, &r, "/home/dev/apple"), None);
        let root = RemoteRoot { server: SshServer::default(), path: "/".into() };
        assert_eq!(to_remote(&mirror, &root, &mirror.join("etc")).as_deref(), Some("/etc"));
        assert_eq!(to_remote(&mirror, &root, &mirror).as_deref(), Some("/"));
    }
}
