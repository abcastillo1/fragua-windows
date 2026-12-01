//! Windows version of `notify.rs`: notifications as a notification-area balloon
//! (`Shell_NotifyIcon` + `NIF_INFO`), which Windows 10 shows as a toast and keeps in the Action
//! Center. Unlike WinRT toasts this needs no AppUserModelID / Start-menu shortcut, so it works
//! from `cargo run` and from a plain .exe. The tray icon appears with the first notification.

use std::sync::OnceLock;
use std::sync::mpsc;

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Shell::{NIF_ICON, NIF_INFO, NIF_TIP, NIIF_INFO, NIM_ADD, NIM_MODIFY, NOTIFYICONDATAW, Shell_NotifyIconW};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, HWND_MESSAGE, IDI_APPLICATION, LoadIconW, MSG, PostMessageW, RegisterClassW, TranslateMessage, WM_APP,
    WNDCLASSW,
};

#[derive(Clone, Copy)]
pub enum Source {
    WhatsApp,
    Claude,
    /// No image attached (calendar, mail…): the app icon only.
    Plain,
}

const TRAY_ID: u32 = 1;
const WM_SHOW: u32 = WM_APP + 1;

struct Tray {
    hwnd: usize,
    queue: mpsc::Sender<(String, String)>,
}

static TRAY: OnceLock<Option<Tray>> = OnceLock::new();

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Copy `s` into a fixed UTF-16 field, truncated, NUL-terminated.
fn fill(dst: &mut [u16], s: &str) {
    let n = dst.len() - 1;
    let mut i = 0;
    for u in s.encode_utf16().take(n) {
        dst[i] = u;
        i += 1;
    }
    dst[i] = 0;
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    // SAFETY: default handling for everything (the tray icon sends nothing we act on).
    unsafe { DefWindowProcW(hwnd, msg, w, l) }
}

fn icon_data(hwnd: HWND) -> NOTIFYICONDATAW {
    // SAFETY: zeroed POD struct, then the required fields.
    let mut d: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
    d.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
    d.hWnd = hwnd;
    d.uID = TRAY_ID;
    d
}

/// Message-only window + tray icon on their own thread (the icon lives as long as it does).
fn tray() -> Option<&'static Tray> {
    TRAY.get_or_init(|| {
        let (queue, rx) = mpsc::channel::<(String, String)>();
        let (ready_tx, ready_rx) = mpsc::channel::<usize>();
        std::thread::Builder::new()
            .name("notifications".into())
            .spawn(move || {
                // SAFETY: Win32 window + message loop owned by this thread.
                unsafe {
                    let inst = GetModuleHandleW(std::ptr::null());
                    let class = wide("FraguaNotifications");
                    let wc = WNDCLASSW { lpfnWndProc: Some(wndproc), hInstance: inst, lpszClassName: class.as_ptr(), ..std::mem::zeroed() };
                    RegisterClassW(&wc);
                    let title = wide("Fragua");
                    let hwnd = CreateWindowExW(0, class.as_ptr(), title.as_ptr(), 0, 0, 0, 0, 0, HWND_MESSAGE, std::ptr::null_mut(), inst, std::ptr::null());
                    if hwnd.is_null() {
                        let _ = ready_tx.send(0);
                        return;
                    }
                    let mut d = icon_data(hwnd);
                    d.uFlags = NIF_ICON | NIF_TIP;
                    // The app icon (resource 1, see build.rs), else the generic one.
                    let own = LoadIconW(inst, 1 as _);
                    d.hIcon = if own.is_null() { LoadIconW(std::ptr::null_mut(), IDI_APPLICATION) } else { own };
                    fill(&mut d.szTip, "Fragua");
                    Shell_NotifyIconW(NIM_ADD, &d);
                    let _ = ready_tx.send(hwnd as usize);
                    let mut msg: MSG = std::mem::zeroed();
                    while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
                        if msg.message == WM_SHOW {
                            while let Ok((title, body)) = rx.try_recv() {
                                let mut d = icon_data(hwnd);
                                d.uFlags = NIF_INFO;
                                d.dwInfoFlags = NIIF_INFO;
                                fill(&mut d.szInfoTitle, &title);
                                fill(&mut d.szInfo, if body.is_empty() { " " } else { &body });
                                Shell_NotifyIconW(NIM_MODIFY, &d);
                            }
                        }
                        TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                }
            })
            .ok()?;
        let hwnd = ready_rx.recv().ok().filter(|h| *h != 0)?;
        Some(Tray { hwnd, queue })
    })
    .as_ref()
}

pub fn init() {}

pub fn notify(_source: Source, title: &str, subtitle: &str, body: &str) {
    let text = match (subtitle.is_empty(), body.is_empty()) {
        (true, _) => body.to_string(),
        (false, true) => subtitle.to_string(),
        (false, false) => format!("{subtitle}\n{body}"),
    };
    let Some(t) = tray() else {
        eprintln!("notify: {title} | {text}");
        return;
    };
    let _ = t.queue.send((title.to_string(), text));
    // SAFETY: the window belongs to the tray thread, which stays alive for the process.
    unsafe {
        PostMessageW(t.hwnd as HWND, WM_SHOW, 0, 0);
    }
}
