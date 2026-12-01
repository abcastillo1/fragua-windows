//! zsh integration: after every command the shell prints its duration and exit status, and
//! "command not found" gets a readable message with a suggestion. Loaded through ZDOTDIR,
//! which then hands control back to the user's own startup files (never modified).
//!
//! Windows: PowerShell gets the same block markers (plus the absolute folder, used as the
//! terminal's cwd) from `shell/pwsh/fragua.ps1`, passed with `-EncodedCommand` after the
//! user's profile: no file to run, so the execution policy is left alone.

use std::collections::HashMap;
use std::path::PathBuf;

const ZSHENV: &str = include_str!("../shell/zsh/.zshenv");
const INTEGRATION: &str = include_str!("../shell/zsh/jt-integration.zsh");
const PWSH_INTEGRATION: &str = include_str!("../shell/pwsh/fragua.ps1");

/// Windows default shell: PowerShell 7 when installed, else Windows PowerShell, with the
/// integration script loaded after the profile.
pub fn windows_shell() -> (String, Vec<String>) {
    let exe = if code_quality::which("pwsh").is_some() { "pwsh.exe" } else { "powershell.exe" };
    (exe.into(), vec!["-NoLogo".into(), "-NoExit".into(), "-EncodedCommand".into(), encoded_command(PWSH_INTEGRATION)])
}

/// File where a terminal's PowerShell writes its folder at every prompt (`JT_CWD_FILE`). A
/// side channel because Windows can't read another process's cwd, and Windows 10's ConPTY
/// drops the OSC 8 markers that carry it on macOS.
pub fn cwd_file(terminal_id: &str) -> PathBuf {
    workspace_state::state_dir().join("shell").join("cwd").join(terminal_id)
}

/// Folder last reported through [`cwd_file`], if it still exists.
pub fn reported_cwd(terminal_id: &str) -> Option<PathBuf> {
    if !cfg!(windows) {
        return None;
    }
    let p = PathBuf::from(std::fs::read_to_string(cwd_file(terminal_id)).ok()?.trim());
    p.is_dir().then_some(p)
}

/// `-EncodedCommand` takes base64 of the UTF-16LE script.
fn encoded_command(script: &str) -> String {
    use base64::Engine;
    let bytes: Vec<u8> = script.encode_utf16().flat_map(u16::to_le_bytes).collect();
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

/// Claude hook settings (see claude_ide::hook_settings_json), used by the `claude` wrapper.
fn claude_settings_env(env: &mut HashMap<String, String>) {
    let settings = workspace_state::state_dir().join("claude-hooks.json");
    let body = crate::claude_tools::settings_json();
    if std::fs::read_to_string(&settings).ok().as_deref() != Some(body.as_str()) {
        let _ = std::fs::create_dir_all(workspace_state::state_dir());
        let _ = std::fs::write(&settings, &body);
    }
    env.insert("JT_CLAUDE_SETTINGS".into(), settings.to_string_lossy().into_owned());
}

fn dir() -> PathBuf {
    workspace_state::state_dir().join("shell/zsh")
}

/// Write the scripts (only when changed) and return the env vars that activate them.
pub fn env_for_shell() -> HashMap<String, String> {
    let mut env = HashMap::new();
    if cfg!(windows) {
        claude_settings_env(&mut env);
        return env;
    }
    let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".into());
    if !shell.ends_with("/zsh") {
        return env;
    }
    let d = dir();
    let write = |name: &str, body: &str| -> std::io::Result<()> {
        let p = d.join(name);
        if std::fs::read_to_string(&p).ok().as_deref() != Some(body) {
            std::fs::create_dir_all(&d)?;
            std::fs::write(p, body)?;
        }
        Ok(())
    };
    if write(".zshenv", ZSHENV).is_err() || write("jt-integration.zsh", INTEGRATION).is_err() {
        return env; // fall back to a plain shell
    }
    claude_settings_env(&mut env);
    if let Ok(user) = std::env::var("ZDOTDIR") {
        env.insert("JT_USER_ZDOTDIR".into(), user);
    }
    env.insert("ZDOTDIR".into(), d.to_string_lossy().into_owned());
    env
}

// zsh integration: Unix shells only.
#[cfg(all(test, unix))]
mod tests {
    use std::time::{Duration, Instant};
    use terminal_engine::{Mark, Palette, SessionConfig, Snapshot, TermDims, TerminalSession, parse_mark_uri};

    fn screen(s: &TerminalSession) -> String {
        let mut snap = Snapshot::default();
        s.snapshot(&mut snap);
        (0..30).map(|r| snap.row_text(r)).collect::<Vec<_>>().join("\n")
    }

    #[test]
    fn zsh_emits_block_markers() {
        let home = std::env::temp_dir().join(format!("jt-zsh-m-{}", std::process::id()));
        std::fs::create_dir_all(home.join("proj")).unwrap();
        let home = home.canonicalize().unwrap();
        std::fs::write(home.join("proj/package.json"), "{}").unwrap();
        // A user hook that clobbers $? must not break the exit status we report.
        std::fs::write(home.join(".zshrc"), "other() { true }\nprecmd_functions+=(other)\n").unwrap();
        let mut cfg = SessionConfig::default();
        cfg.program = Some(("/bin/zsh".into(), vec!["-i".into()]));
        cfg.cwd = Some(home.join("proj"));
        cfg.env.insert("HOME".into(), home.to_string_lossy().into());
        cfg.env.insert("ZDOTDIR".into(), concat!(env!("CARGO_MANIFEST_DIR"), "/shell/zsh").into());
        cfg.env.insert("JT_USER_ZDOTDIR".into(), home.to_string_lossy().into());
        let (s, _rx) = TerminalSession::spawn(cfg, TermDims::new(100, 30, 8, 16), Palette::dark()).unwrap();
        std::thread::sleep(Duration::from_millis(500));
        s.write(b"false\r\recho hi\rgti\r".as_slice());
        let deadline = Instant::now() + Duration::from_secs(8);
        loop {
            let mut snap = Snapshot::default();
            s.snapshot(&mut snap);
            let ends: Vec<String> = snap.marks.iter().filter(|m| m.1 == Mark::End).map(|m| m.2.clone()).collect();
            let prompts = snap.marks.iter().filter(|m| m.1 == Mark::Prompt).count();
            let codes: Vec<String> = ends.iter().map(|u| parse_mark_uri(u).unwrap().1["code"].clone()).collect();
            if codes == ["1", "0", "127"] && prompts == 4 {
                let text = screen(&s);
                assert!(text.contains("did you mean git?"), "{text}");
                // The typed command carries the cmd mark.
                let cmd_row = (0..snap.rows).find(|r| snap.row_text(*r).starts_with("echo hi")).expect("command row");
                assert_eq!(snap.row(cmd_row)[0].mark, Mark::Cmd);
                let p = parse_mark_uri(&snap.marks[0].2).unwrap().1;
                assert_eq!(p["cwd"], "~/proj");
                break;
            }
            assert!(Instant::now() < deadline, "markers: {:?}\n{}", snap.marks, screen(&s));
            std::thread::sleep(Duration::from_millis(100));
        }
        drop(s);
        let _ = std::fs::remove_dir_all(home);
    }
}

#[cfg(test)]
mod claude_mouse_probe {
    use std::time::Duration;
    use terminal_engine::{Palette, SessionConfig, Snapshot, TermDims, TerminalSession};

    /// Manual check against the real `claude` (no prompt is sent): does its TUI enable mouse
    /// tracking? Run with `cargo test -- --ignored claude_enables_mouse`.
    #[test]
    #[ignore]
    fn claude_enables_mouse() {
        let mut cfg = SessionConfig::default();
        cfg.program = Some(("claude".into(), vec![]));
        cfg.cwd = Some(std::path::PathBuf::from(std::env::var("HOME").unwrap()).join("Desktop/repositories/employees"));
        for (k, _) in std::env::vars().filter(|(k, _)| k.starts_with("CLAUDE")) {
            cfg.env.insert(k, String::new());
        }
        let (s, _rx) = TerminalSession::spawn(cfg, TermDims::new(120, 40, 8, 16), Palette::dark()).unwrap();
        std::thread::sleep(Duration::from_secs(8));
        let mut snap = Snapshot::default();
        s.snapshot(&mut snap);
        let m = snap.mode;
        println!("alt={} click={} drag={} motion={} sgr={}", m.alt_screen, m.mouse_click, m.mouse_drag, m.mouse_motion, m.sgr_mouse);
    }
}

#[cfg(test)]
mod pwsh_tests {
    #[test]
    fn encoded_command_is_utf16le_base64() {
        use base64::Engine;
        let enc = super::encoded_command("echo é");
        let raw = base64::engine::general_purpose::STANDARD.decode(enc).unwrap();
        let units: Vec<u16> = raw.chunks(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        assert_eq!(String::from_utf16(&units).unwrap(), "echo é");
    }

    /// Run the integration script, call `prompt` once and return what it printed.
    #[cfg(windows)]
    fn run_prompt(env: &[(&str, &str)]) -> String {
        let (exe, mut args) = super::windows_shell();
        // Replace -NoExit with a command that prints the prompt once and quits.
        args.retain(|a| a != "-NoExit");
        let script = format!("{}\n$p = prompt; [Console]::Out.Write($p)", super::PWSH_INTEGRATION);
        let n = args.len();
        args[n - 1] = super::encoded_command(&script);
        let out = std::process::Command::new(exe).args(&args).envs(env.iter().copied()).current_dir(std::env::temp_dir()).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    /// Default: the user's prompt stays, the folder goes to JT_CWD_FILE.
    #[test]
    #[cfg(windows)]
    fn powershell_reports_cwd_and_keeps_prompt() {
        let f = std::env::temp_dir().join(format!("jt-cwd-{}", std::process::id()));
        let text = run_prompt(&[("JT_CWD_FILE", &f.to_string_lossy()), ("JT_NATIVE_PROMPT", "")]);
        assert!(!text.contains("jt://"), "{text:?}");
        assert!(text.contains("PS "), "{text:?}");
        let reported = std::fs::read_to_string(&f).unwrap();
        let _ = std::fs::remove_file(&f);
        let tmp = std::env::temp_dir().canonicalize().unwrap();
        assert_eq!(std::path::Path::new(&reported).canonicalize().unwrap(), tmp);
    }

    /// JT_NATIVE_PROMPT=1: block markers with the absolute folder.
    #[test]
    #[cfg(windows)]
    fn powershell_native_prompt_emits_markers() {
        let text = run_prompt(&[("JT_NATIVE_PROMPT", "1")]);
        assert!(text.contains("jt://prompt?cwd="), "{text:?}");
        assert!(text.contains("&path="), "{text:?}");
        assert!(text.contains("jt://cmd"), "{text:?}");
    }
}
