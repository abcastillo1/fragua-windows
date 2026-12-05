//! App-wide WhatsApp glue (one per process, not per window): reconnects at launch, macOS
//! notifications, the unread count on the Dock badge, and drafts of messages Claude wants to
//! send through the MCP tool (they go to the chat's composer, never straight out).
#![allow(unexpected_cfgs)] // objc 0.2 macros

use futures::StreamExt;
use gpui::App;
use whatsapp::{Update, WhatsApp};

/// Dock-badge owner id for WhatsApp's unread count (windows use their entity ids).
const DOCK_OWNER: u64 = u64::MAX - 7;

#[cfg(target_os = "macos")]
fn app_is_active() -> bool {
    use objc::runtime::{NO, Object};
    use objc::{class, msg_send, sel, sel_impl};
    unsafe {
        let app: *mut Object = msg_send![class!(NSApplication), sharedApplication];
        let active: objc::runtime::BOOL = msg_send![app, isActive];
        active != NO
    }
}
#[cfg(not(target_os = "macos"))]
/// TODO non-macOS: whether one of our windows is focused. "No" means notifications still show.
fn app_is_active() -> bool {
    false
}

static STARTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Unread count for the Dock badge (0 while the plugin or its Dock setting is off).
fn dock_unread() -> usize {
    if !crate::plugins::setting(crate::plugins::WHATSAPP, "dock_badge") {
        return 0;
    }
    WhatsApp::running().iter().map(|wa| wa.store().total_unread() as usize).sum()
}

/// The WhatsApp plugin or its settings changed: repaint the Dock badge.
pub fn refresh_dock() {
    crate::claude_bridge::set_dock_count(DOCK_OWNER, dock_unread());
}

/// Idempotent: also called when the WhatsApp plugin is switched on.
pub fn init(cx: &mut App) {
    super::wa_link::init(cx);
    if STARTED.swap(true, std::sync::atomic::Ordering::SeqCst) {
        return refresh_dock();
    }
    super::wa_auto::init(cx);
    // Only start the services of accounts linked before (no cost otherwise).
    let linked: Vec<_> = whatsapp::accounts::list().into_iter().filter(|a| WhatsApp::account_linked(&a.id)).collect();
    if linked.is_empty() {
        return start_lazy(cx);
    }
    for a in linked {
        listen(WhatsApp::of(&a.id), cx);
    }
}

/// Listen to every account service created so far: after adding or switching accounts (D25).
pub fn ensure_listening(cx: &mut App) {
    for wa in WhatsApp::running() {
        listen(wa, cx);
    }
}

/// Not linked yet: the service starts when the WhatsApp tab is opened; we hook in then.
fn start_lazy(cx: &mut App) {
    cx.spawn(async move |cx| {
        loop {
            gpui::Timer::after(std::time::Duration::from_secs(2)).await;
            if WhatsApp::try_global().is_some() {
                let _ = cx.update(ensure_listening);
                break;
            }
        }
    })
    .detach();
}

/// Accounts already listened to.
static LISTENING: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

fn listen(wa: &'static WhatsApp, cx: &mut App) {
    {
        let mut l = LISTENING.lock().unwrap_or_else(|e| e.into_inner());
        if l.iter().any(|a| a == wa.account()) {
            return;
        }
        l.push(wa.account().to_string());
    }
    let mut rx = wa.subscribe();
    refresh_dock();
    cx.spawn(async move |cx| {
        while let Some(u) = rx.next().await {
            match u {
                Update::Chats => refresh_dock(),
                Update::Messages(chat) => super::wa_auto::on_messages(wa, &chat),
                Update::Notify { chat, title, body } => {
                    let wanted = crate::plugins::setting(crate::plugins::WHATSAPP, "notifications")
                        && (crate::plugins::choice_value(crate::plugins::WHATSAPP, "notify_chats") != "important" || wa.store().chat(&chat).is_some_and(|c| c.important));
                    if wanted && !(app_is_active() && crate::chat_view::is_chat_open(wa.account(), &chat)) {
                        let head = format!("WhatsApp{}", super::wa_auto::account_suffix(wa.account()));
                        crate::notify::notify(crate::notify::Source::WhatsApp, &head, &title, &body);
                    }
                }
                Update::ConfirmSend(req) => {
                    // Never sent straight away: the message lands in the chat's composer, where
                    // the user reviews, edits and sends it.
                    let (id, jid, name) = (req.id, req.chat.clone(), req.chat_name.clone());
                    // Opened in the account the request came from, whichever is selected now.
                    crate::chat_view::queue_draft(wa.account(), req);
                    wa.answer_send(id, whatsapp::SendAnswer::Drafted);
                    let account = wa.account().to_string();
                    let _ = cx.update(|cx| {
                        let ws = cx
                            .active_window()
                            .and_then(|w| w.downcast::<crate::workspace::Workspace>())
                            .or_else(|| crate::workspace::workspace_windows(cx).into_iter().next());
                        if let Some(ws) = ws {
                            let _ = ws.update(cx, |w, window, cx| w.open_chat_in(&account, &jid, &name, window, cx));
                        }
                    });
                }
                _ => {}
            }
        }
    })
    .detach();
}
