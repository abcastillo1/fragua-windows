//! Voice-note transcription with whisper.cpp (`whisper-cli`) and a local ggml model.
//!
//! Nothing to install by hand: on Windows Fragua fetches a pinned whisper.cpp build (~11 MB
//! kept) and a quantized multilingual model (~190 MB) into its own data folder the first time
//! WhatsApp starts ([`ensure`], in the background, once). Elsewhere a Homebrew whisper-cpp is
//! used when present, and the same model is fetched if none is found.
//!
//! Ogg/Opus notes are decoded in-process ([`crate::audio`]); ffmpeg is only used, when
//! installed, for other audio formats (mp3, m4a…) sent as files.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;

/// whisper.cpp build fetched on Windows (pinned; see DECISIONS.md D23).
#[cfg(windows)]
const WHISPER_ZIP: &str = "https://github.com/ggml-org/whisper.cpp/releases/download/b5907/whisper-bin-x64.zip";
/// Good Spanish at a few seconds per note, ~190 MB on disk, ~400 MB RAM only while it runs.
const MODEL_NAME: &str = "ggml-small-q5_1.bin";
const MODEL_URL: &str = "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-small-q5_1.bin";
const MODEL_MIN_BYTES: u64 = 150 * 1024 * 1024;

/// Fragua's own copy of whisper.cpp and its model.
pub fn tools_dir() -> PathBuf {
    crate::data_dir().join("whisper")
}

fn exe(name: &str) -> String {
    if cfg!(windows) { format!("{name}.exe") } else { name.to_string() }
}

fn find_bin(name: &str) -> Option<PathBuf> {
    let name = exe(name);
    let own = tools_dir().join(&name);
    if own.is_file() {
        return Some(own);
    }
    // Apps launched from Finder don't get the shell's PATH: try the usual places first.
    let fixed = ["/opt/homebrew/bin", "/usr/local/bin"].iter().map(|d| Path::new(d).join(&name));
    let path = std::env::var_os("PATH").into_iter().flat_map(|p| std::env::split_paths(&p).map(|d| d.join(&name)).collect::<Vec<_>>());
    fixed.chain(path).find(|p| p.is_file())
}

/// Best model available: `$WHISPER_MODEL`, else the largest multilingual ggml in the usual dirs.
fn find_model() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("WHISPER_MODEL").map(PathBuf::from).filter(|p| p.is_file()) {
        return Some(p);
    }
    let home = platform::home_dir();
    let dirs = [tools_dir(), home.join(".cache/whisper"), home.join(".whisper"), PathBuf::from("/opt/homebrew/share/whisper-cpp/models")];
    // Preference order: good Spanish quality at a few seconds per note.
    let names = ["ggml-small.bin", MODEL_NAME, "ggml-medium.bin", "ggml-large-v3-turbo.bin", "ggml-large-v3.bin", "ggml-base.bin", "ggml-tiny.bin"];
    names.iter().flat_map(|n| dirs.iter().map(move |d| d.join(n))).find(|p| p.is_file())
}

/// Whether whisper-cli and a model are ready. Cheap; true as soon as [`ensure`] finishes.
pub fn available() -> bool {
    static READY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if READY.load(std::sync::atomic::Ordering::Relaxed) {
        return true;
    }
    let ok = find_bin("whisper-cli").is_some() && find_model().is_some();
    READY.store(ok, std::sync::atomic::Ordering::Relaxed);
    ok
}

/// Fetch whatever is missing (whisper-cli on Windows, the model everywhere). Blocking and
/// slow the first time (a ~200 MB download): run it on a background thread. Returns at once
/// when everything is there; concurrent calls wait for the first one.
pub fn ensure() -> Result<(), String> {
    static BUSY: Mutex<()> = Mutex::new(());
    let _turn = BUSY.lock().map_err(|_| "lock")?;
    let dir = tools_dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    #[cfg(windows)]
    if find_bin("whisper-cli").is_none() {
        install_whisper(&dir)?;
    }
    if find_model().is_none() {
        let dest = dir.join(MODEL_NAME);
        download(MODEL_URL, &dest)?;
        if std::fs::metadata(&dest).map(|m| m.len()).unwrap_or(0) < MODEL_MIN_BYTES {
            let _ = std::fs::remove_file(&dest);
            return Err("el modelo de whisper se descargó incompleto".into());
        }
    }
    Ok(())
}

/// `url` → `dest`, through a `.part` file so an interrupted download is never taken as done.
fn download(url: &str, dest: &Path) -> Result<(), String> {
    let part = dest.with_extension("part");
    let resp = ureq::get(url).call().map_err(|e| format!("descargando {url}: {e}"))?;
    let mut body = resp.into_body();
    let mut file = std::fs::File::create(&part).map_err(|e| e.to_string())?;
    std::io::copy(&mut body.as_reader(), &mut file).map_err(|e| format!("descargando {url}: {e}"))?;
    drop(file);
    std::fs::rename(&part, dest).map_err(|e| e.to_string())
}

/// Unpack the release zip with Windows' own `tar` and keep only whisper-cli and its DLLs.
#[cfg(windows)]
fn install_whisper(dir: &Path) -> Result<(), String> {
    let zip = dir.join("whisper-bin.zip");
    download(WHISPER_ZIP, &zip)?;
    let tmp = dir.join("unpack");
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).map_err(|e| e.to_string())?;
    let tar = std::env::var_os("SystemRoot").map(|r| PathBuf::from(r).join("System32").join("tar.exe")).unwrap_or_else(|| "tar.exe".into());
    let ok = platform::command(tar).arg("-xf").arg(&zip).arg("-C").arg(&tmp).stdin(Stdio::null()).status().map_err(|e| e.to_string())?.success();
    let _ = std::fs::remove_file(&zip);
    if !ok {
        let _ = std::fs::remove_dir_all(&tmp);
        return Err("no se pudo descomprimir whisper.cpp".into());
    }
    let release = tmp.join("Release");
    let src = if release.is_dir() { release } else { tmp.clone() };
    let keep = |n: &str| n == "whisper-cli.exe" || (n.ends_with(".dll") && (n.starts_with("whisper") || n.starts_with("ggml")));
    let mut found = false;
    for e in std::fs::read_dir(&src).map_err(|e| e.to_string())?.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if keep(&name) {
            found |= name == "whisper-cli.exe";
            std::fs::rename(e.path(), dir.join(&name)).map_err(|e| e.to_string())?;
        }
    }
    let _ = std::fs::remove_dir_all(&tmp);
    if found { Ok(()) } else { Err("el paquete de whisper.cpp no trae whisper-cli".into()) }
}

/// Transcribe an audio file (blocking; a few seconds per minute of audio).
pub fn transcribe(media: &Path, work_dir: &Path) -> Result<String, String> {
    let whisper = find_bin("whisper-cli").ok_or("whisper todavía no está listo (Fragua lo está instalando)")?;
    let model = find_model().ok_or("el modelo de whisper todavía se está descargando")?;
    std::fs::create_dir_all(work_dir).map_err(|e| e.to_string())?;
    // One whisper at a time (each uses up to 4 cores and ~500 MB), and a temp name no other
    // transcription can share (two chats can have a voice note with the same id).
    static ONE: Mutex<()> = Mutex::new(());
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let wav = work_dir.join(format!("{}-{n}-{}.wav", std::process::id(), media.file_stem().and_then(|s| s.to_str()).unwrap_or("audio")));
    let ext = media.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).unwrap_or_default();
    if ext == "wav" && is_whisper_wav(media) {
        std::fs::copy(media, &wav).map_err(|e| e.to_string())?;
    } else if matches!(ext.as_str(), "ogg" | "opus" | "oga") {
        let bytes = std::fs::read(media).map_err(|e| e.to_string())?;
        std::fs::write(&wav, crate::audio::ogg_to_whisper_wav(&bytes)?).map_err(|e| e.to_string())?;
    } else {
        let ffmpeg = find_bin("ffmpeg").ok_or("este formato de audio necesita ffmpeg")?;
        let ok = background(&ffmpeg)
            .args(["-nostdin", "-loglevel", "error", "-y", "-i"])
            .arg(media)
            .args(["-ar", "16000", "-ac", "1", "-c:a", "pcm_s16le"])
            .arg(&wav)
            .stdin(Stdio::null())
            .status()
            .map_err(|e| e.to_string())?
            .success();
        if !ok {
            let _ = std::fs::remove_file(&wav);
            return Err("ffmpeg no pudo convertir el audio".into());
        }
    }
    let threads = std::thread::available_parallelism().map(|n| n.get().clamp(2, 4)).unwrap_or(4).to_string();
    let out = background(&whisper).arg("-m").arg(&model).args(["-l", "auto", "-nt", "-np", "-t", &threads, "-f"]).arg(&wav).stdin(Stdio::null()).stderr(Stdio::null()).output();
    let _ = std::fs::remove_file(&wav);
    let out = out.map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err("whisper-cli falló".into());
    }
    Ok(clean(&String::from_utf8_lossy(&out.stdout)))
}

/// A 16 kHz mono 16-bit WAV, which whisper takes as is.
fn is_whisper_wav(path: &Path) -> bool {
    use std::io::Read;
    let mut h = [0u8; 36];
    let ok = std::fs::File::open(path).and_then(|mut f| f.read_exact(&mut h)).is_ok();
    ok && &h[0..4] == b"RIFF" && &h[8..16] == b"WAVEfmt " && u16::from_le_bytes([h[22], h[23]]) == 1 && u32::from_le_bytes([h[24], h[25], h[26], h[27]]) == 16_000 && u16::from_le_bytes([h[34], h[35]]) == 16
}

/// `cmd` at low priority, so transcribing never makes the app or the machine feel slow:
/// background QoS (`taskpolicy -b`) on macOS, below-normal priority on Windows.
fn background(cmd: &Path) -> Command {
    #[cfg(target_os = "macos")]
    {
        let mut c = platform::command("/usr/sbin/taskpolicy");
        c.arg("-b").arg(cmd);
        c
    }
    #[cfg(not(target_os = "macos"))]
    {
        #[allow(unused_mut)]
        let mut c = platform::command(cmd);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            const BELOW_NORMAL_PRIORITY_CLASS: u32 = 0x0000_4000;
            c.creation_flags(CREATE_NO_WINDOW | BELOW_NORMAL_PRIORITY_CLASS);
        }
        c
    }
}

/// Join whisper's lines and drop its non-speech markers ("[BLANK_AUDIO]", "[Música]"…).
fn clean(raw: &str) -> String {
    raw.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !(l.starts_with('[') && l.ends_with(']')))
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    #[test]
    fn cleans_markers() {
        assert_eq!(super::clean(" Hola\n[BLANK_AUDIO]\n qué tal \n"), "Hola qué tal");
    }
}
