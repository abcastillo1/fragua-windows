//! Native VPN guard for the external security test (hide.me). It cannot drive the hide.me
//! desktop app's buttons (a GUI app exposes no stable control), and the real network kill switch
//! is hide.me's own setting. What Fragua adds, working with that app:
//!   - reads the current public IP (via a neutral service) and tells Protected vs Exposed by
//!     comparing against the user's recorded real (no-VPN) IP;
//!   - refuses to launch the external test while Exposed;
//!   - a soft kill switch: the findings page watches during a run and alerts loudly if the IP
//!     reverts to the real one;
//!   - a one-click launch of the hide.me app.
//!
//! The real IP baseline lives in `data_dir()/Fragua/vpn.json` (an IP address, not a secret).

use std::path::PathBuf;
use std::process::Stdio;


/// Whether traffic is going through the VPN, as best Fragua can tell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Protection {
    /// Current public IP differs from the recorded real IP: behind the VPN.
    Protected,
    /// Current public IP equals the recorded real IP: NOT behind the VPN.
    Exposed,
    /// No baseline recorded, or the IP could not be read: cannot tell.
    Unknown,
}

#[derive(Clone, Debug)]
pub struct Status {
    pub ip: Option<String>,
    pub real_ip: Option<String>,
    pub protection: Protection,
    pub app_running: bool,
    pub error: Option<String>,
}

fn store_path() -> PathBuf {
    platform::data_dir().join("Fragua").join("vpn.json")
}

/// The recorded real (no-VPN) IP, if any.
pub fn real_ip() -> Option<String> {
    let body = std::fs::read_to_string(store_path()).ok()?;
    let v: serde_json::Value = serde_json::from_str(&body).ok()?;
    v.get("real_ip")?.as_str().map(|s| s.to_string())
}

/// Record (or clear) the real IP baseline.
pub fn set_real_ip(ip: Option<&str>) {
    let path = store_path();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let body = serde_json::json!({ "real_ip": ip });
    let _ = std::fs::write(path, body.to_string());
}

/// Blocking fetch of the current public IP via a neutral service (no personal data sent).
pub fn public_ip() -> Result<String, String> {
    let curl = if cfg!(windows) { "curl" } else { "/usr/bin/curl" };
    let out = platform::command(curl)
        .args(["-sS", "--max-time", "8", "https://api.ipify.org"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| format!("no se pudo ejecutar curl: {e}"))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    let ip = String::from_utf8_lossy(&out.stdout).trim().to_string();
    // Sanity: looks like an IPv4/IPv6 address, not an HTML error page.
    if ip.is_empty() || ip.len() > 45 || !ip.chars().all(|c| c.is_ascii_hexdigit() || matches!(c, '.' | ':')) {
        return Err("respuesta inesperada al consultar la IP".into());
    }
    Ok(ip)
}

/// Is a hide.me process running? (Connected or not — only the IP tells that.)
pub fn app_running() -> bool {
    platform::processes().iter().any(|(_, _, name)| {
        let n = name.to_ascii_lowercase();
        n.contains("hide.me") || n.contains("hideme") || (n.contains("hide") && n.ends_with(".exe"))
    })
}

/// Classify a public IP against the recorded real IP.
pub fn classify(ip: Option<&str>, real: Option<&str>) -> Protection {
    match (ip, real) {
        (Some(ip), Some(real)) if !real.is_empty() => {
            if ip == real { Protection::Exposed } else { Protection::Protected }
        }
        _ => Protection::Unknown,
    }
}

/// Full status: reads the public IP (blocking) and compares to the baseline.
pub fn check() -> Status {
    let real = real_ip();
    let (ip, error) = match public_ip() {
        Ok(ip) => (Some(ip), None),
        Err(e) => (None, Some(e)),
    };
    let protection = classify(ip.as_deref(), real.as_deref());
    Status { ip, real_ip: real, protection, app_running: app_running(), error }
}

/// Launch the hide.me desktop app, or its download page if not found.
pub fn open_app() {
    #[cfg(windows)]
    {
        let mut candidates: Vec<PathBuf> = Vec::new();
        for var in ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"] {
            if let Some(base) = std::env::var_os(var) {
                let base = PathBuf::from(base);
                candidates.push(base.join("hide.me VPN").join("hide.me.exe"));
                candidates.push(base.join("Programs").join("hide.me VPN").join("hide.me.exe"));
            }
        }
        if let Some(exe) = candidates.into_iter().find(|p| p.exists()) {
            platform::open(exe);
            return;
        }
        platform::open("https://hide.me/en/software/windows");
    }
    #[cfg(not(windows))]
    platform::open("https://hide.me/en/software");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classify_compares_against_baseline() {
        assert_eq!(classify(Some("1.2.3.4"), Some("1.2.3.4")), Protection::Exposed);
        assert_eq!(classify(Some("9.9.9.9"), Some("1.2.3.4")), Protection::Protected);
        assert_eq!(classify(Some("9.9.9.9"), None), Protection::Unknown);
        assert_eq!(classify(None, Some("1.2.3.4")), Protection::Unknown);
        assert_eq!(classify(Some("1.2.3.4"), Some("")), Protection::Unknown);
    }
}
