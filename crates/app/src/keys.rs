//! Keyboard shortcuts are written once, macOS style (`cmd-s`, `alt-left`…). On macOS they're
//! used as is. On Windows they're translated to that platform's conventions: ⌘ → Ctrl,
//! word moves on Ctrl+←/→ (⌥ on macOS), line start/end on Home/End (⌘←/→), Alt+F4 to quit,
//! F3 for find next. In terminals, copy/paste and friends move to Ctrl+Shift (Ctrl+C must stay
//! an interrupt), and the window's plain Ctrl shortcuts are released to the shell (see
//! [`terminal_passthrough`]).

/// Translate a macOS-style keystroke for the current platform.
pub fn k(mac: &str) -> String {
    if cfg!(target_os = "macos") { mac.to_string() } else { windows(mac) }
}

/// Same, for bindings that live in a terminal.
pub fn term(mac: &str) -> String {
    if cfg!(target_os = "macos") {
        return mac.to_string();
    }
    match mac {
        "cmd-g" => "f3".into(),
        "cmd-shift-g" => "shift-f3".into(),
        _ => match mac.strip_prefix("cmd-") {
            // cmd-c → ctrl-shift-c (Windows Terminal style), cmd-home → ctrl-shift-home…
            Some(rest) if !rest.starts_with("shift-") => format!("ctrl-shift-{rest}"),
            _ => windows(mac),
        },
    }
}

fn windows(mac: &str) -> String {
    let fixed = match mac {
        "cmd-left" => "home",
        "cmd-right" => "end",
        "cmd-shift-left" => "shift-home",
        "cmd-shift-right" => "shift-end",
        "cmd-up" => "ctrl-home",
        "cmd-down" => "ctrl-end",
        "cmd-shift-up" => "ctrl-shift-home",
        "cmd-shift-down" => "ctrl-shift-end",
        "alt-left" => "ctrl-left",
        "alt-right" => "ctrl-right",
        "alt-shift-left" => "ctrl-shift-left",
        "alt-shift-right" => "ctrl-shift-right",
        "alt-backspace" => "ctrl-backspace",
        "alt-delete" => "ctrl-delete",
        "cmd-backspace" => "ctrl-shift-backspace",
        "cmd-shift-z" => "ctrl-y",
        "cmd-q" => "alt-f4",
        "cmd-g" => "f3",
        "cmd-ctrl-g" => "alt-f3",
        _ => "",
    };
    if !fixed.is_empty() {
        return fixed.to_string();
    }
    mac.split('-').map(|part| if part == "cmd" { "ctrl" } else { part }).collect::<Vec<_>>().join("-")
}

/// Windows: Ctrl shortcuts of the window that shells and TUIs (readline, PSReadLine, vim,
/// Claude Code) need. Bound to `NoAction` in the Terminal context so the key reaches the
/// terminal; the window's versions stay available on Ctrl+Shift (see `extra_window_bindings`).
pub const TERMINAL_PASSTHROUGH: &[&str] = &["ctrl-t", "ctrl-w", "ctrl-n", "ctrl-o", "ctrl-b", "ctrl-j", "ctrl-p"];

/// Menu / hint text: "⌘⇧P" → "Ctrl+Shift+P" on Windows, unchanged on macOS.
pub fn label(mac: &str) -> String {
    if cfg!(target_os = "macos") {
        return mac.to_string();
    }
    // Shortcuts that `windows()` remaps to something other than Ctrl+same key.
    match mac {
        "⌘⇧Z" => return "Ctrl+Y".into(),
        "⌘Q" => return "Alt+F4".into(),
        "⌘K" => return "Ctrl+Shift+K".into(), // terminal clear (Ctrl+K belongs to the shell)
        _ => {}
    }
    let mut text = mac.replace("⌘Space", "Alt+Space").replace("⌘-click", "Ctrl+click");
    if text.contains(' ') {
        // Inside sentences ⌘G / ⌘⇧G are find next / previous (F3 / Shift+F3 here).
        text = text.replace("⌘⇧G", "Shift+F3").replace("⌘G", "F3");
    }
    let mut out = String::new();
    for c in text.chars() {
        match c {
            '⌘' => out.push_str("Ctrl+"),
            '⌃' => out.push_str("Ctrl+"),
            '⌥' => out.push_str("Alt+"),
            '⇧' => out.push_str("Shift+"),
            '↩' => out.push_str("Enter"),
            '⌫' => out.push_str("Backspace"),
            c => out.push(c),
        }
    }
    out.replace("Ctrl+Ctrl+", "Ctrl+")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn translates_for_the_platform() {
        if cfg!(target_os = "macos") {
            assert_eq!(k("cmd-s"), "cmd-s");
            assert_eq!(term("cmd-c"), "cmd-c");
            assert_eq!(label("⌘⇧P"), "⌘⇧P");
            return;
        }
        assert_eq!(k("cmd-s"), "ctrl-s");
        assert_eq!(k("cmd-shift-p"), "ctrl-shift-p");
        assert_eq!(k("alt-cmd-c"), "alt-ctrl-c");
        assert_eq!(k("alt-left"), "ctrl-left");
        assert_eq!(k("cmd-right"), "end");
        assert_eq!(k("cmd-q"), "alt-f4");
        assert_eq!(k("ctrl-tab"), "ctrl-tab");
        assert_eq!(k("enter"), "enter");
        assert_eq!(term("cmd-c"), "ctrl-shift-c");
        assert_eq!(term("cmd-home"), "ctrl-shift-home");
        assert_eq!(term("cmd-shift-g"), "shift-f3");
        assert_eq!(label("⌘⇧P"), "Ctrl+Shift+P");
        assert_eq!(label("⌃⌘V"), "Ctrl+V");
        // Every translated keystroke must parse.
        for s in ["cmd-s", "cmd-left", "alt-shift-right", "cmd-ctrl-g", "cmd--", "cmd-=", "cmd-,", "cmd-[", "cmd-shift-]", "cmd-/"] {
            gpui::Keystroke::parse(&k(s)).unwrap_or_else(|e| panic!("{s}: {e}"));
        }
    }
}
