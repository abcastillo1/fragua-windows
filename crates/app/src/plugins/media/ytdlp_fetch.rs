//! The player's own copy of `yt-dlp`: when none is installed, Fragua downloads the official
//! standalone build from the project's GitHub releases (checked against the release's
//! `SHA2-256SUMS`) into its state folder, instead of asking the user to install it. The copy is
//! refreshed in the background when it gets old, since YouTube changes often break old versions.
//! Runs on the player's background threads (blocking I/O).

use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, SystemTime};

use sha2::{Digest, Sha256};

const RELEASES: &str = "https://github.com/yt-dlp/yt-dlp/releases/latest/download";
/// Older than this, a fresh copy is fetched (the current one keeps working meanwhile).
const MAX_AGE: Duration = Duration::from_secs(14 * 24 * 3600);

/// Release asset for this platform, None where there is no standalone build.
fn asset() -> Option<&'static str> {
    if cfg!(windows) {
        Some("yt-dlp.exe")
    } else if cfg!(target_os = "macos") {
        Some("yt-dlp_macos")
    } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        Some("yt-dlp_linux")
    } else if cfg!(all(target_os = "linux", target_arch = "aarch64")) {
        Some("yt-dlp_linux_aarch64")
    } else {
        None
    }
}

fn managed_path() -> PathBuf {
    super::music::music_dir().join("bin").join(if cfg!(windows) { "yt-dlp.exe" } else { "yt-dlp" })
}

/// One download at a time (several searches may ask at once).
static FETCHING: Mutex<()> = Mutex::new(());

/// Fragua's copy, downloading it first if needed. Err: a short message for the player.
pub fn managed() -> Result<PathBuf, String> {
    let path = managed_path();
    let _guard = FETCHING.lock().unwrap_or_else(|e| e.into_inner());
    if path.is_file() {
        if is_old(&path) {
            std::thread::spawn(|| {
                let _lock = FETCHING.lock().unwrap_or_else(|e| e.into_inner());
                let _ = download(&managed_path());
            });
        }
        return Ok(path);
    }
    download(&path).map_err(|e| format!("No se pudo preparar el reproductor: {e}"))?;
    Ok(path)
}

fn is_old(path: &std::path::Path) -> bool {
    let modified = std::fs::metadata(path).and_then(|m| m.modified()).unwrap_or(SystemTime::UNIX_EPOCH);
    SystemTime::now().duration_since(modified).is_ok_and(|age| age > MAX_AGE)
}

fn download(path: &std::path::Path) -> Result<(), String> {
    let asset = asset().ok_or("yt-dlp no tiene versión para este sistema")?;
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(300))).build().into();
    let get = |url: String, limit: u64| -> Result<Vec<u8>, String> {
        agent.get(&url).call().map_err(|e| format!("sin conexión ({e})"))?.body_mut().with_config().limit(limit).read_to_vec().map_err(|e| e.to_string())
    };
    let sums = String::from_utf8(get(format!("{RELEASES}/SHA2-256SUMS"), 64 * 1024)?).map_err(|e| e.to_string())?;
    let expected = expected_hash(&sums, asset).ok_or("falta la firma de la descarga")?;
    let bytes = get(format!("{RELEASES}/{asset}"), 200 * 1024 * 1024)?;
    if hex(&Sha256::digest(&bytes)) != expected {
        return Err("la descarga no coincide con su firma".into());
    }
    let dir = path.parent().ok_or("ruta inválida")?;
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let tmp = path.with_extension("download");
    std::fs::write(&tmp, &bytes).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755)).map_err(|e| e.to_string())?;
    }
    // Windows can't replace a running exe; the old copy stays until the next refresh then.
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        e.to_string()
    })
}

/// The hash of `asset` in a `sha256sum`-style list ("<hex>  <name>").
fn expected_hash(sums: &str, asset: &str) -> Option<String> {
    sums.lines().find_map(|l| {
        let mut parts = l.split_whitespace();
        let (hash, name) = (parts.next()?, parts.next()?);
        (name.trim_start_matches('*') == asset && hash.len() == 64).then(|| hash.to_ascii_lowercase())
    })
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_platform_hash() {
        let a = "a".repeat(64);
        let b = "B".repeat(64);
        let sums = format!("{a}  yt-dlp\n{b}  yt-dlp.exe\n{a}  yt-dlp_macos\n");
        assert_eq!(expected_hash(&sums, "yt-dlp.exe"), Some("b".repeat(64)));
        assert_eq!(expected_hash(&sums, "yt-dlp_linux"), None);
        assert_eq!(expected_hash("short  yt-dlp.exe", "yt-dlp.exe"), None);
        assert_eq!(hex(&Sha256::digest(b"abc"))[..8], *"ba7816bf");
    }
}
