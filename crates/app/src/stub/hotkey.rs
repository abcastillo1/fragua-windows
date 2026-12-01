//! Non-macOS stand-in for `hotkey.rs` (Carbon `RegisterEventHotKey`). Same key/modifier
//! constants so callers compile; registration reports "unsupported".
//! TODO Windows: RegisterHotKey on a message-only window.

#![allow(dead_code)]

use futures::channel::mpsc::UnboundedReceiver;

pub const CMD_KEY: u32 = 1 << 8;
pub const SHIFT_KEY: u32 = 1 << 9;
pub const OPTION_KEY: u32 = 1 << 11;
pub const CONTROL_KEY: u32 = 1 << 12;
pub const KVK_SPACE: u32 = 49;
pub const KVK_M: u32 = 46;
pub const KVK_V: u32 = 9;
pub const KVK_LEFT: u32 = 123;
pub const KVK_RIGHT: u32 = 124;

pub fn register(_key_code: u32, _modifiers: u32, label: &str) -> Result<UnboundedReceiver<()>, String> {
    Err(format!("global hotkey {label} is not supported on this OS yet"))
}

pub fn register_cmd_space() -> Result<UnboundedReceiver<()>, String> {
    register(KVK_SPACE, CMD_KEY, "Ctrl+Space")
}
