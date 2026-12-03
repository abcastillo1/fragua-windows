//! System-wide hotkeys on Windows (`RegisterHotKey`). Same API as the macOS module: key codes
//! and modifier masks are the Carbon ones and get translated here. ⌘ maps to Alt for ⌘Space
//! (Ctrl+Space is the IME switch) and to Ctrl otherwise.

use std::ffi::c_void;

use futures::channel::mpsc::{UnboundedReceiver, unbounded};

pub const CMD_KEY: u32 = 1 << 8;
pub const SHIFT_KEY: u32 = 1 << 9;
pub const OPTION_KEY: u32 = 1 << 11;
pub const CONTROL_KEY: u32 = 1 << 12;
pub const KVK_SPACE: u32 = 49;
pub const KVK_M: u32 = 46;
pub const KVK_V: u32 = 9;
pub const KVK_LEFT: u32 = 123;
pub const KVK_RIGHT: u32 = 124;

const MOD_ALT: u32 = 0x1;
const MOD_CONTROL: u32 = 0x2;
const MOD_SHIFT: u32 = 0x4;
const MOD_NOREPEAT: u32 = 0x4000;
const WM_HOTKEY: u32 = 0x0312;
const WM_QUIT: u32 = 0x0012;

#[repr(C)]
struct Msg {
    hwnd: *mut c_void,
    message: u32,
    wparam: usize,
    lparam: isize,
    time: u32,
    pt: [i32; 2],
}

#[link(name = "user32")]
unsafe extern "system" {
    fn RegisterHotKey(hwnd: *mut c_void, id: i32, modifiers: u32, vk: u32) -> i32;
    fn UnregisterHotKey(hwnd: *mut c_void, id: i32) -> i32;
    fn GetMessageW(msg: *mut Msg, hwnd: *mut c_void, min: u32, max: u32) -> i32;
    fn PostThreadMessageW(thread: u32, msg: u32, wparam: usize, lparam: isize) -> i32;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetCurrentThreadId() -> u32;
}

fn translate(key_code: u32, modifiers: u32) -> Option<(u32, u32)> {
    let vk = match key_code {
        KVK_SPACE => 0x20,
        KVK_M => 0x4D,
        KVK_V => 0x56,
        KVK_LEFT => 0x25,
        KVK_RIGHT => 0x27,
        _ => return None,
    };
    let mut m = MOD_NOREPEAT;
    if modifiers & CMD_KEY != 0 {
        m |= if key_code == KVK_SPACE && modifiers & !CMD_KEY == 0 { MOD_ALT } else { MOD_CONTROL };
    }
    if modifiers & OPTION_KEY != 0 {
        m |= MOD_ALT;
    }
    if modifiers & CONTROL_KEY != 0 {
        m |= MOD_CONTROL;
    }
    if modifiers & SHIFT_KEY != 0 {
        m |= MOD_SHIFT;
    }
    Some((vk, m))
}

pub fn register(key_code: u32, modifiers: u32, label: &str) -> Result<UnboundedReceiver<()>, String> {
    register_ref(key_code, modifiers, label).map(|(rx, _)| rx)
}

/// The message-loop thread that owns the hotkey.
pub struct Registered(u32);

pub fn unregister(r: Registered) {
    // SAFETY: plain message post; the thread unregisters and exits on WM_QUIT.
    unsafe { PostThreadMessageW(r.0, WM_QUIT, 0, 0) };
}

/// Each hotkey lives on its own thread with a message loop (WM_HOTKEY goes to the thread
/// that registered it).
pub fn register_ref(key_code: u32, modifiers: u32, label: &str) -> Result<(UnboundedReceiver<()>, Registered), String> {
    let (vk, mods) = translate(key_code, modifiers).ok_or_else(|| format!("{label}: tecla no soportada en Windows"))?;
    let (tx, rx) = unbounded();
    let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<u32, String>>();
    let label = label.to_string();
    std::thread::Builder::new()
        .name("hotkey".into())
        .spawn(move || unsafe {
            if RegisterHotKey(std::ptr::null_mut(), 1, mods, vk) == 0 {
                let _ = ready_tx.send(Err(format!("RegisterHotKey({label}) failed; another app may own it")));
                return;
            }
            let _ = ready_tx.send(Ok(GetCurrentThreadId()));
            let mut msg: Msg = std::mem::zeroed();
            while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
                if msg.message == WM_HOTKEY && tx.unbounded_send(()).is_err() {
                    break;
                }
            }
            UnregisterHotKey(std::ptr::null_mut(), 1);
        })
        .map_err(|e| e.to_string())?;
    let thread = ready_rx.recv().map_err(|e| e.to_string())??;
    Ok((rx, Registered(thread)))
}

/// ⌘Space on the Mac; Alt+Space here.
pub fn register_cmd_space() -> Result<UnboundedReceiver<()>, String> {
    register(KVK_SPACE, CMD_KEY, "Alt+Space")
}
