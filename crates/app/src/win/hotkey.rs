//! Windows version of `hotkey.rs`: system-wide hotkeys with `RegisterHotKey` on a dedicated
//! thread (its message queue receives `WM_HOTKEY`; no window needed). Same constants as the
//! macOS module, mapped to Windows keys: ⌘ and ⌥ → Alt, ⌃ → Ctrl, ⇧ → Shift. So ⌘Space (the
//! launcher) is Alt+Space, like PowerToys Run.

#![allow(dead_code)]

use std::collections::HashMap;
use std::sync::mpsc;
use std::sync::{Mutex, OnceLock};

use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, RegisterHotKey, VK_LEFT, VK_RIGHT, VK_SPACE};
use windows_sys::Win32::UI::WindowsAndMessaging::{GetMessageW, MSG, PM_NOREMOVE, PeekMessageW, PostThreadMessageW, WM_APP, WM_HOTKEY};

// Carbon-style values, as in the macOS module (callers combine these).
pub const CMD_KEY: u32 = 1 << 8;
pub const SHIFT_KEY: u32 = 1 << 9;
pub const OPTION_KEY: u32 = 1 << 11;
pub const CONTROL_KEY: u32 = 1 << 12;
pub const KVK_SPACE: u32 = 49;
pub const KVK_M: u32 = 46;
pub const KVK_V: u32 = 9;
pub const KVK_LEFT: u32 = 123;
pub const KVK_RIGHT: u32 = 124;

fn virtual_key(kvk: u32) -> Option<u32> {
    Some(match kvk {
        KVK_SPACE => VK_SPACE as u32,
        KVK_M => b'M' as u32,
        KVK_V => b'V' as u32,
        KVK_LEFT => VK_LEFT as u32,
        KVK_RIGHT => VK_RIGHT as u32,
        _ => return None,
    })
}

fn modifiers(m: u32) -> u32 {
    let mut out = MOD_NOREPEAT;
    if m & (CMD_KEY | OPTION_KEY) != 0 {
        out |= MOD_ALT;
    }
    if m & CONTROL_KEY != 0 {
        out |= MOD_CONTROL;
    }
    if m & SHIFT_KEY != 0 {
        out |= MOD_SHIFT;
    }
    out
}

/// Human label of a combination, Windows style ("Alt+Space").
pub fn label(key_code: u32, mods: u32) -> String {
    let mut s = String::new();
    if mods & CONTROL_KEY != 0 {
        s.push_str("Ctrl+");
    }
    if mods & (CMD_KEY | OPTION_KEY) != 0 {
        s.push_str("Alt+");
    }
    if mods & SHIFT_KEY != 0 {
        s.push_str("Shift+");
    }
    s.push_str(match key_code {
        KVK_SPACE => "Space",
        KVK_M => "M",
        KVK_V => "V",
        KVK_LEFT => "Left",
        KVK_RIGHT => "Right",
        _ => "?",
    });
    s
}

struct Request {
    vk: u32,
    mods: u32,
    reply: mpsc::Sender<Result<UnboundedReceiver<()>, String>>,
}

struct Worker {
    thread_id: u32,
    requests: mpsc::Sender<Request>,
}

static WORKER: OnceLock<Mutex<Worker>> = OnceLock::new();

/// The hotkey thread: registers requested keys (RegisterHotKey binds them to the calling
/// thread) and forwards each WM_HOTKEY to that key's channel.
fn worker() -> &'static Mutex<Worker> {
    WORKER.get_or_init(|| {
        let (req_tx, req_rx) = mpsc::channel::<Request>();
        let (id_tx, id_rx) = mpsc::channel::<u32>();
        std::thread::Builder::new()
            .name("hotkeys".into())
            .spawn(move || {
                let mut senders: HashMap<i32, UnboundedSender<()>> = HashMap::new();
                let mut next_id = 1i32;
                // SAFETY: plain Win32 message-queue calls on this thread.
                unsafe {
                    let mut msg: MSG = std::mem::zeroed();
                    // Create the queue before anyone posts to it.
                    PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_NOREMOVE);
                    let _ = id_tx.send(GetCurrentThreadId());
                    while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
                        match msg.message {
                            WM_HOTKEY => {
                                if let Some(tx) = senders.get(&(msg.wParam as i32)) {
                                    let _ = tx.unbounded_send(());
                                }
                            }
                            WM_APP => {
                                while let Ok(r) = req_rx.try_recv() {
                                    let id = next_id;
                                    next_id += 1;
                                    if RegisterHotKey(std::ptr::null_mut(), id, r.mods, r.vk) == 0 {
                                        let e = std::io::Error::last_os_error();
                                        let _ = r.reply.send(Err(format!("RegisterHotKey failed ({e}); another app may own it")));
                                    } else {
                                        let (tx, rx) = unbounded();
                                        senders.insert(id, tx);
                                        let _ = r.reply.send(Ok(rx));
                                    }
                                }
                            }
                            _ => {}
                        }
                    }
                }
            })
            .expect("spawn hotkey thread");
        let thread_id = id_rx.recv().unwrap_or(0);
        Mutex::new(Worker { thread_id, requests: req_tx })
    })
}

/// Register a system-wide hotkey (macOS virtual key code + modifier mask, mapped to Windows).
/// Each press arrives as `()` on the returned channel.
pub fn register(key_code: u32, mods: u32, _label: &str) -> Result<UnboundedReceiver<()>, String> {
    let label = label(key_code, mods);
    let vk = virtual_key(key_code).ok_or_else(|| format!("{label}: key not mapped on Windows"))?;
    let (reply_tx, reply_rx) = mpsc::channel();
    {
        let w = worker().lock().map_err(|e| e.to_string())?;
        if w.thread_id == 0 {
            return Err("hotkey thread did not start".into());
        }
        w.requests.send(Request { vk, mods: modifiers(mods), reply: reply_tx }).map_err(|e| e.to_string())?;
        // SAFETY: posting to a thread whose queue exists (created before its id was sent).
        if unsafe { PostThreadMessageW(w.thread_id, WM_APP, 0, 0) } == 0 {
            return Err(format!("{label}: {}", std::io::Error::last_os_error()));
        }
    }
    reply_rx.recv_timeout(std::time::Duration::from_secs(2)).map_err(|_| format!("{label}: no answer from the hotkey thread"))?.map_err(|e| format!("{label}: {e}"))
}

/// ⌘Space on macOS; Alt+Space here.
pub fn register_cmd_space() -> Result<UnboundedReceiver<()>, String> {
    register(KVK_SPACE, CMD_KEY, "Alt+Space")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_mac_combinations() {
        assert_eq!(label(KVK_SPACE, CMD_KEY), "Alt+Space");
        assert_eq!(label(KVK_V, CMD_KEY | CONTROL_KEY), "Ctrl+Alt+V");
        assert_eq!(modifiers(CMD_KEY | SHIFT_KEY), MOD_NOREPEAT | MOD_ALT | MOD_SHIFT);
        assert_eq!(virtual_key(KVK_M), Some(b'M' as u32));
    }

    #[test]
    fn registers_an_unusual_combination() {
        // Ctrl+Alt+Shift+Right is very unlikely to be taken by another app.
        let rx = register(KVK_RIGHT, CONTROL_KEY | OPTION_KEY | SHIFT_KEY, "test");
        assert!(rx.is_ok(), "{:?}", rx.err());
    }
}
