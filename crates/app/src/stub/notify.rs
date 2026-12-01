//! Non-macOS stand-in for `notify.rs` (UNUserNotificationCenter). Logs to stderr for now.
//! TODO Windows: toast notifications (needs an AppUserModelID / installed shortcut).

#[derive(Clone, Copy)]
pub enum Source {
    WhatsApp,
    Claude,
    /// No image attached (calendar, mail…): the app icon only.
    Plain,
}

pub fn init() {}

pub fn notify(_source: Source, title: &str, subtitle: &str, body: &str) {
    eprintln!("notify: {title} | {subtitle} | {body}");
}
