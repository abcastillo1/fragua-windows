//! Windows clipboard access for the clipboard history plugin: change counter, reading text and
//! Explorer files, the foreground app, re-activating it and pasting with Ctrl+V.
//!
//! Copies that password managers mark as private are skipped, like `org.nspasteboard.Concealed`
//! on macOS: the `ExcludeClipboardContentFromMonitorProcessing` / `Clipboard Viewer Ignore`
//! formats, or `CanIncludeInClipboardHistory` set to 0.

use std::path::PathBuf;

use windows_sys::Win32::Foundation::{BOOL, CloseHandle, HWND, LPARAM, MAX_PATH};
use windows_sys::Win32::System::DataExchange::{CloseClipboard, GetClipboardData, GetClipboardSequenceNumber, IsClipboardFormatAvailable, OpenClipboard, RegisterClipboardFormatW};
use windows_sys::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, SendInput, VK_CONTROL};
use windows_sys::Win32::UI::Shell::{DragQueryFileW, HDROP};
use windows_sys::Win32::UI::WindowsAndMessaging::{EnumWindows, GetForegroundWindow, GetWindowThreadProcessId, IsWindowVisible, SetForegroundWindow, ShowWindow, SW_RESTORE, IsIconic};

const CF_UNICODETEXT: u32 = 13;
const CF_HDROP: u32 = 15;

pub enum Content {
    Text(String),
    Files(Vec<String>),
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Increments on every clipboard change (like NSPasteboard's changeCount).
pub fn sequence() -> i64 {
    // SAFETY: no arguments.
    unsafe { GetClipboardSequenceNumber() as i64 }
}

fn format(name: &str) -> u32 {
    let n = wide(name);
    // SAFETY: NUL-terminated name.
    unsafe { RegisterClipboardFormatW(n.as_ptr()) }
}

/// Clipboard opened for the lifetime of the guard.
struct Open;
impl Open {
    fn new() -> Option<Self> {
        // Another app may hold it for a moment: retry briefly.
        for _ in 0..5 {
            // SAFETY: no owner window.
            if unsafe { OpenClipboard(std::ptr::null_mut()) } != 0 {
                return Some(Open);
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        None
    }
}
impl Drop for Open {
    fn drop(&mut self) {
        // SAFETY: we opened it.
        unsafe { CloseClipboard() };
    }
}

/// Bytes of a clipboard format's global block (clipboard must be open).
unsafe fn data(fmt: u32) -> Option<Vec<u8>> {
    unsafe {
        let h = GetClipboardData(fmt);
        if h.is_null() {
            return None;
        }
        let p = GlobalLock(h as _) as *const u8;
        if p.is_null() {
            return None;
        }
        let v = std::slice::from_raw_parts(p, GlobalSize(h as _)).to_vec();
        GlobalUnlock(h as _);
        Some(v)
    }
}

fn private_copy() -> bool {
    // SAFETY: format ids from RegisterClipboardFormat; clipboard open by the caller.
    unsafe {
        if IsClipboardFormatAvailable(format("ExcludeClipboardContentFromMonitorProcessing")) != 0 || IsClipboardFormatAvailable(format("Clipboard Viewer Ignore")) != 0 {
            return true;
        }
        let allow = format("CanIncludeInClipboardHistory");
        if IsClipboardFormatAvailable(allow) != 0 {
            if let Some(d) = data(allow) {
                return d.len() >= 4 && u32::from_ne_bytes([d[0], d[1], d[2], d[3]]) == 0;
            }
        }
        false
    }
}

/// What's on the clipboard now: files (from Explorer) first, then text. Images: TODO.
pub fn read() -> Option<Content> {
    let _open = Open::new()?;
    if private_copy() {
        return None;
    }
    // SAFETY: clipboard open; handles only used while it is.
    unsafe {
        if IsClipboardFormatAvailable(CF_HDROP) != 0 {
            let h = GetClipboardData(CF_HDROP) as HDROP;
            if !h.is_null() {
                let n = DragQueryFileW(h, u32::MAX, std::ptr::null_mut(), 0);
                let mut files = Vec::new();
                for i in 0..n {
                    let len = DragQueryFileW(h, i, std::ptr::null_mut(), 0) as usize;
                    let mut buf = vec![0u16; len + 1];
                    DragQueryFileW(h, i, buf.as_mut_ptr(), buf.len() as u32);
                    files.push(String::from_utf16_lossy(&buf[..len]));
                }
                if !files.is_empty() {
                    return Some(Content::Files(files));
                }
            }
        }
        if IsClipboardFormatAvailable(CF_UNICODETEXT) != 0 {
            let d = data(CF_UNICODETEXT)?;
            let units: Vec<u16> = d.chunks_exact(2).map(|c| u16::from_ne_bytes([c[0], c[1]])).take_while(|u| *u != 0).collect();
            let text = String::from_utf16_lossy(&units);
            if !text.trim().is_empty() {
                return Some(Content::Text(text));
            }
        }
    }
    None
}

/// (pid, app name, exe path) of the foreground window's process.
pub fn foreground_app() -> Option<(i32, String, String)> {
    // SAFETY: plain Win32 queries; the process handle is closed.
    unsafe {
        let w = GetForegroundWindow();
        if w.is_null() {
            return None;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(w, &mut pid);
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        let mut path = String::new();
        if !h.is_null() {
            let mut buf = [0u16; MAX_PATH as usize * 4];
            let mut len = buf.len() as u32;
            if QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, buf.as_mut_ptr(), &mut len) != 0 {
                path = String::from_utf16_lossy(&buf[..len as usize]);
            }
            CloseHandle(h);
        }
        let name = PathBuf::from(&path).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        Some((pid as i32, name, path))
    }
}

struct Find {
    pid: u32,
    hwnd: HWND,
}

unsafe extern "system" fn find_window(hwnd: HWND, l: LPARAM) -> BOOL {
    // SAFETY: l is the &mut Find passed to EnumWindows below.
    unsafe {
        let f = &mut *(l as *mut Find);
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, &mut pid);
        if pid == f.pid && IsWindowVisible(hwnd) != 0 {
            f.hwnd = hwnd;
            return 0; // stop
        }
        1
    }
}

/// Bring the process's first visible top-level window to the front.
pub fn activate(pid: i32) {
    let mut f = Find { pid: pid as u32, hwnd: std::ptr::null_mut() };
    // SAFETY: callback only touches `f` during the call.
    unsafe {
        EnumWindows(Some(find_window), &mut f as *mut Find as LPARAM);
        if !f.hwnd.is_null() {
            if IsIconic(f.hwnd) != 0 {
                ShowWindow(f.hwnd, SW_RESTORE);
            }
            SetForegroundWindow(f.hwnd);
        }
    }
}

/// Synthesize Ctrl+V for the foreground app.
pub fn send_ctrl_v() {
    let key = |vk: u16, up: bool| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: vk, wScan: 0, dwFlags: if up { KEYEVENTF_KEYUP } else { 0 }, time: 0, dwExtraInfo: 0 } },
    };
    let inputs = [key(VK_CONTROL, false), key(b'V' as u16, false), key(b'V' as u16, true), key(VK_CONTROL, true)];
    // SAFETY: array of initialised INPUT structs.
    unsafe {
        SendInput(inputs.len() as u32, inputs.as_ptr(), std::mem::size_of::<INPUT>() as i32);
    }
}

/// Put files on the clipboard (pastes them in Explorer, attaches them in mail…).
pub fn write_files(files: &[String]) {
    let paths: Vec<&std::path::Path> = files.iter().map(std::path::Path::new).collect();
    platform::copy_files_to_clipboard(&paths);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "replaces the real clipboard; run with --ignored"]
    fn reads_back_copied_files() {
        let dir = std::env::temp_dir().join(format!("jt-clip-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (a, b) = (dir.join("a.txt"), dir.join("b c.txt"));
        std::fs::write(&a, b"a").unwrap();
        std::fs::write(&b, b"b").unwrap();
        let before = sequence();
        write_files(&[a.to_string_lossy().into_owned(), b.to_string_lossy().into_owned()]);
        assert_ne!(sequence(), before, "clipboard change counter moves");
        match read() {
            Some(Content::Files(f)) => assert_eq!(f, vec![a.to_string_lossy().into_owned(), b.to_string_lossy().into_owned()]),
            _ => panic!("files not read back"),
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
