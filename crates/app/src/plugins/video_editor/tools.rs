//! External programs the video editor runs (node, ffmpeg, ffprobe, Chromium) and how to find them from a GUI app,
//! whose PATH lacks Homebrew and nvm.

use std::env;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub struct Tools {
    pub node: PathBuf,
    pub ffmpeg: PathBuf,
    pub ffprobe: PathBuf,
    pub chrome: Option<PathBuf>,
}

impl Tools {
    /// Finds each binary; a missing one stays a bare name ("node") so running it fails with a clear error.
    pub fn locate() -> Tools {
        let dirs = search_dirs();
        let find = |name: &str| dirs.iter().map(|d| d.join(name)).find(|p| is_exec(p)).unwrap_or_else(|| PathBuf::from(name));
        Tools { node: find("node"), ffmpeg: find("ffmpeg"), ffprobe: find("ffprobe"), chrome: chrome() }
    }

    /// What was not really found ("node", "ffmpeg", "ffprobe", "chromium").
    pub fn missing(&self) -> Vec<&'static str> {
        let mut out = Vec::new();
        for (name, p) in [("node", &self.node), ("ffmpeg", &self.ffmpeg), ("ffprobe", &self.ffprobe)] {
            if !is_exec(p) {
                out.push(name);
            }
        }
        if !self.chrome.as_deref().is_some_and(is_exec) {
            out.push("chromium");
        }
        out
    }

    /// PATH for children: the folders of node and ffmpeg first (a music.mjs calls `ffmpeg` by name), then ours.
    pub fn path_env(&self) -> OsString {
        let mut dirs: Vec<PathBuf> = Vec::new();
        for p in [&self.node, &self.ffmpeg] {
            if let Some(d) = p.parent().filter(|d| d.is_absolute()) {
                if !dirs.iter().any(|x| x == d) {
                    dirs.push(d.to_path_buf());
                }
            }
        }
        dirs.extend(env::var_os("PATH").map(|p| env::split_paths(&p).collect::<Vec<_>>()).unwrap_or_default());
        env::join_paths(dirs).unwrap_or_default()
    }
}

/// Kills a whole process group (a child spawned with `process_group(0)`: its pid is the group id).
pub fn kill_group(pid: u32) {
    #[cfg(unix)]
    {
        unsafe extern "C" {
            fn kill(pid: i32, sig: i32) -> i32;
        }
        const SIGKILL: i32 = 9;
        if let Ok(pid) = i32::try_from(pid)
            && pid > 0
        {
            // SAFETY: plain libc kill(2) on a negative pid = that process group.
            unsafe { kill(-pid, SIGKILL) };
        }
    }
}

fn search_dirs() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = env::var_os("PATH").map(|p| env::split_paths(&p).collect()).unwrap_or_default();
    dirs.extend(["/opt/homebrew/bin", "/usr/local/bin"].map(PathBuf::from));
    if let Some(home) = env::var_os("HOME") {
        // nvm: newest version first
        let base = Path::new(&home).join(".nvm/versions/node");
        let mut vs: Vec<(Vec<u64>, PathBuf)> = std::fs::read_dir(&base)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| {
                let name = e.file_name().to_string_lossy().into_owned();
                let v = name.strip_prefix('v')?.split('.').map(|n| n.parse().ok()).collect::<Option<Vec<u64>>>()?;
                Some((v, e.path().join("bin")))
            })
            .collect();
        vs.sort_by(|a, b| b.0.cmp(&a.0));
        dirs.extend(vs.into_iter().map(|v| v.1));
    }
    dirs
}

fn is_exec(p: &Path) -> bool {
    let Ok(m) = std::fs::metadata(p) else { return false };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        m.is_file() && m.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    m.is_file()
}

/// $CHROME_PATH, else the newest Playwright Chromium (Chrome for Testing, run with --headless=new), else the newest
/// Playwright headless shell, else an installed Chrome. Chrome for Testing goes first: its frames are pixel-identical to
/// the studio's render.mjs (Playwright launches that same binary), at the same speed as the shell (~50 ms a 1080p frame);
/// the shell starts faster but antialiases some gradients slightly differently.
fn chrome() -> Option<PathBuf> {
    if let Some(p) = env::var_os("CHROME_PATH").map(PathBuf::from).filter(|p| is_exec(p)) {
        return Some(p);
    }
    let home = env::var_os("HOME").map(PathBuf::from)?;
    let cache = home.join(if cfg!(target_os = "macos") { "Library/Caches/ms-playwright" } else { ".cache/ms-playwright" });
    let newest = |prefix: &str| -> Vec<PathBuf> {
        let mut ds: Vec<(u64, PathBuf)> = std::fs::read_dir(&cache)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| Some((e.file_name().to_str()?.strip_prefix(prefix)?.parse().ok()?, e.path())))
            .collect();
        ds.sort_by(|a, b| b.0.cmp(&a.0));
        ds.into_iter().map(|d| d.1).collect()
    };
    let app = "Google Chrome for Testing.app/Contents/MacOS/Google Chrome for Testing";
    for d in newest("chromium-") {
        let ps = [d.join("chrome-mac-arm64").join(app), d.join("chrome-mac").join(app), d.join("chrome-linux64/chrome"), d.join("chrome-linux/chrome")];
        if let Some(p) = ps.into_iter().find(|p| is_exec(p)) {
            return Some(p);
        }
    }
    let shells = ["chrome-headless-shell-mac-arm64", "chrome-headless-shell-mac-x64", "chrome-headless-shell-linux64"];
    for d in newest("chromium_headless_shell-") {
        if let Some(p) = shells.iter().map(|s| d.join(s).join("chrome-headless-shell")).find(|p| is_exec(p)) {
            return Some(p);
        }
    }
    ["/Applications/Google Chrome.app/Contents/MacOS/Google Chrome", "/Applications/Chromium.app/Contents/MacOS/Chromium"]
        .map(PathBuf::from)
        .into_iter()
        .find(|p| is_exec(p))
}
