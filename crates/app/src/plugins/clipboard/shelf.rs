//! Clipboard shelf: the history as a strip of cards that drops out of the notch (or the top
//! center of a screen without one) when the mouse reaches the top edge there, or with ⌃⌘V.
//!
//! * Cards show what was copied: text, link, color swatch, image or file thumbnail.
//! * Click / Enter pastes into the app that was in front; ←/→ move; Space / ↓ opens the
//!   preview (color in every notation, the full image, the whole text…).
//! * Images and files drag out as files (a native AppKit drag session).
//! * Moving the mouse away (when opened from the notch), Esc or clicking elsewhere closes it.
//!
//! Mouse tracking uses NSEvent monitors (no polling): each move only checks whether the pointer
//! touches the top edge of its screen; the rest happens on the main thread when it does.

#![allow(unexpected_cfgs)] // objc 0.2 macros

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use futures::StreamExt;
use futures::channel::mpsc::{UnboundedSender, unbounded};
use gpui::{
    AnyElement, App, AppContext, Bounds, Focusable, ClickEvent, Context, Entity, Global, Hsla, Keystroke, MouseButton, MouseDownEvent, MouseMoveEvent, ObjectFit, Pixels, Point, Render, ScrollHandle, Subscription,
    Window, WindowBackgroundAppearance, WindowBounds, WindowHandle, WindowKind, WindowOptions, div, img, linear_color_stop, linear_gradient, point, prelude::*, px, size,
};
use objc::runtime::{BOOL, Class, Object, Sel, YES};
use objc::{Encode, Encoding, class, msg_send, sel, sel_impl};

use super::history::{self, Clip, History, Kind};
use crate::plugins::{self, CLIPBOARD};
use crate::text_input::{TextInput, TextInputEvent};
use crate::theme;

/// Shelf width (content), concave top corners, cards.
const W: f32 = 820.;
const EAR: f32 = 12.;
const CARD_W: f32 = 172.;
const CARD_H: f32 = 124.;
/// Room under the shelf for the opening overshoot.
const OVERSHOOT: f32 = 14.;
const PREVIEW_H: f32 = 392.;
const GAP: f32 = 10.;
/// Cards rendered at most (the search narrows the rest).
const SHOWN: usize = 150;
const OPEN_MS: f32 = 460.;
const CLOSE_MS: f32 = 200.;
const PREVIEW_MS: f32 = 260.;
const BLUE: u32 = 0x3b82f6;

/// Shelf on screen (the mouse monitors then report every move, for the leave check).
static OPEN: AtomicBool = AtomicBool::new(false);
/// A native drag of an asset is running (don't close under it).
static DRAGGING: AtomicBool = AtomicBool::new(false);
static MOVES: Mutex<Option<UnboundedSender<()>>> = Mutex::new(None);

fn white(a: f32) -> Hsla {
    gpui::hsla(0., 0., 1., a)
}

fn black(a: f32) -> Hsla {
    gpui::hsla(0., 0., 0., a)
}

fn hex(c: u32) -> Hsla {
    gpui::rgb(c).into()
}

// ---- geometry (AppKit, bottom-left origin) -------------------------------------------------

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
struct NSPoint {
    x: f64,
    y: f64,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
struct NSSize {
    w: f64,
    h: f64,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
struct NSRect {
    o: NSPoint,
    s: NSSize,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
struct NSEdgeInsets {
    top: f64,
    left: f64,
    bottom: f64,
    right: f64,
}

unsafe impl Encode for NSPoint {
    fn encode() -> Encoding {
        unsafe { Encoding::from_str("{CGPoint=dd}") }
    }
}
unsafe impl Encode for NSSize {
    fn encode() -> Encoding {
        unsafe { Encoding::from_str("{CGSize=dd}") }
    }
}
unsafe impl Encode for NSRect {
    fn encode() -> Encoding {
        unsafe { Encoding::from_str("{CGRect={CGPoint=dd}{CGSize=dd}}") }
    }
}
unsafe impl Encode for NSEdgeInsets {
    fn encode() -> Encoding {
        unsafe { Encoding::from_str("{NSEdgeInsets=dddd}") }
    }
}

impl NSRect {
    fn max_y(&self) -> f64 {
        self.o.y + self.s.h
    }
    fn contains(&self, p: NSPoint, margin: f64) -> bool {
        p.x >= self.o.x - margin && p.x <= self.o.x + self.s.w + margin && p.y >= self.o.y - margin && p.y <= self.max_y() + margin
    }
}

/// A screen and where its notch (or the top center, without one) is.
#[derive(Clone, Copy, Debug)]
struct Screen {
    frame: NSRect,
    notch_x0: f64,
    notch_x1: f64,
    notch_h: f64,
}

fn mouse() -> NSPoint {
    unsafe { msg_send![class!(NSEvent), mouseLocation] }
}

fn screen_at(p: NSPoint) -> Option<Screen> {
    unsafe {
        let screens: *mut Object = msg_send![class!(NSScreen), screens];
        if screens.is_null() {
            return None;
        }
        let n: usize = msg_send![screens, count];
        for i in 0..n {
            let s: *mut Object = msg_send![screens, objectAtIndex: i];
            let f: NSRect = msg_send![s, frame];
            // The top edge itself belongs to the screen (mouseLocation can be == maxY).
            if p.x < f.o.x || p.x >= f.o.x + f.s.w || p.y < f.o.y || p.y > f.max_y() {
                continue;
            }
            let mut notch = None;
            let has_insets: BOOL = msg_send![s, respondsToSelector: sel!(safeAreaInsets)];
            if has_insets == YES {
                let insets: NSEdgeInsets = msg_send![s, safeAreaInsets];
                if insets.top > 0. {
                    let l: NSRect = msg_send![s, auxiliaryTopLeftArea];
                    let r: NSRect = msg_send![s, auxiliaryTopRightArea];
                    if l.s.w > 0. && r.s.w > 0. {
                        notch = Some((f.o.x + l.s.w, f.o.x + f.s.w - r.s.w, insets.top));
                    }
                }
            }
            let (x0, x1, h) = notch.unwrap_or_else(|| {
                let visible: NSRect = msg_send![s, visibleFrame];
                let bar = (f.max_y() - visible.max_y()).clamp(0., 40.);
                let mid = f.o.x + f.s.w / 2.;
                (mid - 95., mid + 95., if bar > 0. { bar } else { 24. })
            });
            return Some(Screen { frame: f, notch_x0: x0, notch_x1: x1, notch_h: h });
        }
        None
    }
}

/// The pointer touches the top edge over the notch.
fn in_hot_zone(p: NSPoint) -> bool {
    screen_at(p).is_some_and(|s| p.y >= s.frame.max_y() - 2.5 && p.x >= s.notch_x0 - 18. && p.x <= s.notch_x1 + 18.)
}

fn mouse_buttons_down() -> bool {
    let b: usize = unsafe { msg_send![class!(NSEvent), pressedMouseButtons] };
    b != 0
}

// ---- watching the mouse -------------------------------------------------------------------

#[derive(Default)]
struct ShelfGlobal {
    window: Option<WindowHandle<Shelf>>,
    /// Window frame (AppKit coordinates) for the leave check.
    frame: NSRect,
    /// Opened from the notch: leaving it closes it (not when opened with the hotkey).
    via_hover: bool,
    arming: bool,
    leaving: bool,
}

impl Global for ShelfGlobal {}

/// Install the mouse monitors (once).
pub fn init(cx: &mut App) {
    if cx.has_global::<ShelfGlobal>() {
        return;
    }
    cx.set_global(ShelfGlobal::default());
    let (tx, mut rx) = unbounded::<()>();
    if let Ok(mut m) = MOVES.lock() {
        *m = Some(tx.clone());
    }
    unsafe { install_monitors(tx) };
    cx.spawn(async move |cx| {
        while rx.next().await.is_some() {
            // A burst of moves → one check.
            while rx.try_recv().is_ok() {}
            if cx.update(on_mouse_moved).is_err() {
                break;
            }
        }
    })
    .detach();
    // Manual testing without hovering the notch.
    if std::env::var_os("JT_SHELF_AT_START").is_some() {
        cx.spawn(async move |cx| {
            cx.background_executor().timer(Duration::from_secs(3)).await;
            let _ = cx.update(|cx| open(false, cx));
        })
        .detach();
    }
}

fn ping() {
    if let Some(tx) = MOVES.lock().ok().and_then(|m| m.clone()) {
        let _ = tx.unbounded_send(());
    }
}

unsafe fn install_monitors(tx: UnboundedSender<()>) {
    // Cheap filter on every move: only the top edge (or anything while the shelf is open).
    fn wanted() -> bool {
        if OPEN.load(Ordering::Relaxed) {
            return true;
        }
        let p = mouse();
        screen_at(p).is_some_and(|s| p.y >= s.frame.max_y() - 2.5)
    }
    const MOUSE_MOVED: u64 = 1 << 5;
    unsafe {
        let t1 = tx.clone();
        let global = block::ConcreteBlock::new(move |_ev: *mut Object| {
            if wanted() {
                let _ = t1.unbounded_send(());
            }
        })
        .copy();
        let _: *mut Object = msg_send![class!(NSEvent), addGlobalMonitorForEventsMatchingMask: MOUSE_MOVED handler: &*global];
        std::mem::forget(global);
        let local = block::ConcreteBlock::new(move |ev: *mut Object| -> *mut Object {
            if wanted() {
                let _ = tx.unbounded_send(());
            }
            ev
        })
        .copy();
        let _: *mut Object = msg_send![class!(NSEvent), addLocalMonitorForEventsMatchingMask: MOUSE_MOVED handler: &*local];
        std::mem::forget(local);
    }
}

fn on_mouse_moved(cx: &mut App) {
    let p = mouse();
    if cx.global::<ShelfGlobal>().window.is_some() {
        let g = cx.global_mut::<ShelfGlobal>();
        if !g.via_hover || g.frame.contains(p, 28.) {
            g.leaving = false;
            return;
        }
        if g.leaving || DRAGGING.load(Ordering::Relaxed) {
            return;
        }
        g.leaving = true;
        cx.spawn(async move |cx| {
            cx.background_executor().timer(Duration::from_millis(420)).await;
            let _ = cx.update(|cx| {
                let g = cx.global_mut::<ShelfGlobal>();
                if !std::mem::take(&mut g.leaving) || DRAGGING.load(Ordering::Relaxed) || g.frame.contains(mouse(), 28.) {
                    return;
                }
                close(cx);
            });
        })
        .detach();
        return;
    }
    if !plugins::setting(CLIPBOARD, "notch_hover") || !in_hot_zone(p) || mouse_buttons_down() || cx.global::<ShelfGlobal>().arming {
        return;
    }
    // A short dwell, so passing through the top edge doesn't open it.
    cx.global_mut::<ShelfGlobal>().arming = true;
    cx.spawn(async move |cx| {
        cx.background_executor().timer(Duration::from_millis(90)).await;
        let _ = cx.update(|cx| {
            cx.global_mut::<ShelfGlobal>().arming = false;
            if cx.global::<ShelfGlobal>().window.is_none() && in_hot_zone(mouse()) && !mouse_buttons_down() {
                open(true, cx);
            }
        });
    })
    .detach();
}

// ---- window ---------------------------------------------------------------------------------

/// ⌃⌘V: open on the screen under the mouse, or close.
pub fn toggle(cx: &mut App) {
    init(cx);
    if cx.global::<ShelfGlobal>().window.is_some() {
        close(cx);
    } else {
        open(false, cx);
    }
}

/// Animate out and remove the window.
fn close(cx: &mut App) {
    if let Some(w) = cx.global::<ShelfGlobal>().window {
        let _ = w.update(cx, |s, _, cx| s.close_then(None, cx));
    }
}

fn remove_window(cx: &mut App) {
    let g = cx.global_mut::<ShelfGlobal>();
    g.leaving = false;
    if let Some(w) = g.window.take() {
        let _ = w.update(cx, |_, window, _| window.remove_window());
        // The window's decoded images are freed once it's gone; malloc keeps those big blocks
        // cached (dirty) unless asked to hand them back.
        cx.spawn(async move |cx| {
            cx.background_executor().timer(Duration::from_secs(2)).await;
            crate::plugins::ai_usage::usage_stats::release_freed_memory();
        })
        .detach();
    }
    OPEN.store(false, Ordering::Relaxed);
}

fn ns_window_of(window: &Window) -> *mut Object {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    match HasWindowHandle::window_handle(window).map(|h| h.as_raw()) {
        Ok(RawWindowHandle::AppKit(h)) => unsafe {
            let view = h.ns_view.as_ptr() as *mut Object;
            msg_send![view, window]
        },
        _ => std::ptr::null_mut(),
    }
}

/// Let the panel sit over the menu bar / notch: AppKit pushes titled windows below it.
extern "C" fn keep_frame(_: &Object, _: Sel, rect: NSRect, _screen: *mut Object) -> NSRect {
    rect
}

unsafe fn allow_over_menu_bar(ns: *mut Object) {
    unsafe extern "C" {
        fn object_getClass(obj: *const Object) -> *mut Class;
        fn class_addMethod(cls: *mut Class, name: Sel, imp: *const std::ffi::c_void, types: *const std::ffi::c_char) -> BOOL;
    }
    static DONE: std::sync::Once = std::sync::Once::new();
    DONE.call_once(|| unsafe {
        let cls = object_getClass(ns);
        let types = c"{CGRect={CGPoint=dd}{CGSize=dd}}@:{CGRect={CGPoint=dd}{CGSize=dd}}@";
        class_addMethod(cls, sel!(constrainFrameRect:toScreen:), keep_frame as *const std::ffi::c_void, types.as_ptr());
    });
}

unsafe fn set_frame(ns: *mut Object, f: NSRect) {
    if !ns.is_null() {
        unsafe {
            let _: () = msg_send![ns, setFrame: f display: YES];
        }
    }
}

fn open(via_hover: bool, cx: &mut App) {
    let Some(history) = history::global(cx) else { return };
    let p = mouse();
    let Some(scr) = screen_at(p) else { return };
    let prev_app = history::frontmost_pid();
    let notch_h = scr.notch_h as f32;
    let shelf_h = shelf_height(notch_h);
    let win_w = W + 2. * EAR;
    let h = shelf_h + OVERSHOOT;
    let center = (scr.notch_x0 + scr.notch_x1) / 2.;
    let top = scr.frame.max_y();
    let frame = NSRect { o: NSPoint { x: center - win_w as f64 / 2., y: top - h as f64 }, s: NSSize { w: win_w as f64, h: h as f64 } };
    // GPUI: top-left origin, relative to the primary screen.
    let primary_h = cx.primary_display().map(|d| f32::from(d.bounds().size.height)).unwrap_or(top as f32);
    let origin = point(px(frame.o.x as f32), px(primary_h - top as f32));
    let display_id = cx
        .displays()
        .iter()
        .find(|d| {
            let b = d.bounds();
            let (x, y) = (origin.x + px(win_w / 2.), origin.y + px(1.));
            x >= b.origin.x && x < b.origin.x + b.size.width && y >= b.origin.y && y < b.origin.y + b.size.height
        })
        .map(|d| d.id());
    let notch_w = ((scr.notch_x1 - scr.notch_x0) as f32).clamp(120., 260.);
    let opened = cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::new(origin, size(px(win_w), px(h))))),
            titlebar: None,
            focus: true,
            show: true,
            kind: WindowKind::PopUp,
            is_movable: false,
            is_resizable: false,
            is_minimizable: false,
            display_id,
            window_background: WindowBackgroundAppearance::Transparent,
            app_id: Some("dev.juan.terminal".into()),
            ..Default::default()
        },
        |window, cx| {
            let ns = ns_window_of(window);
            unsafe {
                allow_over_menu_bar(ns);
                set_frame(ns, frame);
                if !ns.is_null() {
                    for b in 0..3u64 {
                        let btn: *mut Object = msg_send![ns, standardWindowButton: b];
                        if !btn.is_null() {
                            let _: () = msg_send![btn, setHidden: YES];
                        }
                    }
                    let _: () = msg_send![ns, setHasShadow: objc::runtime::NO];
                }
            }
            let geo = Geometry { ns_window: ns as usize, center, top, notch_w, notch_h, shelf_h };
            cx.new(|cx| Shelf::new(history, geo, prev_app, window, cx))
        },
    );
    match opened {
        Ok(handle) => {
            let g = cx.global_mut::<ShelfGlobal>();
            g.window = Some(handle);
            g.frame = frame;
            g.via_hover = via_hover;
            g.leaving = false;
            OPEN.store(true, Ordering::Relaxed);
        }
        Err(e) => crate::startup_log(&format!("clipboard shelf window: {e:#}")),
    }
}

/// Search row + chips + cards, below the notch.
fn shelf_height(notch_h: f32) -> f32 {
    top_pad(notch_h) + 40. + 8. + 36. + 14. + CARD_H + 18.
}

fn top_pad(notch_h: f32) -> f32 {
    notch_h.max(14.) + 6.
}

// ---- native drag of files -------------------------------------------------------------------

extern "C" fn drag_mask(_: &Object, _: Sel, _session: *mut Object, _context: isize) -> usize {
    1 // NSDragOperationCopy
}

extern "C" fn drag_ended(_: &Object, _: Sel, _session: *mut Object, _at: NSPoint, _op: usize) {
    DRAGGING.store(false, Ordering::Relaxed);
    ping();
}

fn drag_source() -> *mut Object {
    static SOURCE: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *SOURCE.get_or_init(|| unsafe {
        let cls: &Class = match Class::get("FraguaClipDragSource") {
            Some(c) => c,
            None => {
                let Some(mut decl) = objc::declare::ClassDecl::new("FraguaClipDragSource", class!(NSObject)) else { return 0 };
                decl.add_method(sel!(draggingSession:sourceOperationMaskForDraggingContext:), drag_mask as extern "C" fn(&Object, Sel, *mut Object, isize) -> usize);
                decl.add_method(sel!(draggingSession:endedAtPoint:operation:), drag_ended as extern "C" fn(&Object, Sel, *mut Object, NSPoint, usize));
                if let Some(p) = objc::runtime::Protocol::get("NSDraggingSource") {
                    decl.add_protocol(p);
                }
                decl.register()
            }
        };
        let obj: *mut Object = msg_send![cls, new];
        obj as usize
    }) as *mut Object
}

/// Start dragging `files` out of the window (called while handling a mouse-dragged event).
unsafe fn begin_drag(ns_window: *mut Object, files: &[String], thumb: Option<&Path>) -> bool {
    unsafe {
        let source = drag_source();
        if ns_window.is_null() || source.is_null() || files.is_empty() {
            return false;
        }
        let view: *mut Object = msg_send![ns_window, contentView];
        let app: *mut Object = msg_send![class!(NSApplication), sharedApplication];
        let event: *mut Object = msg_send![app, currentEvent];
        if view.is_null() || event.is_null() {
            return false;
        }
        let in_window: NSPoint = msg_send![event, locationInWindow];
        let nil: *mut Object = std::ptr::null_mut();
        let at: NSPoint = msg_send![view, convertPoint: in_window fromView: nil];
        let items: *mut Object = msg_send![class!(NSMutableArray), array];
        let ws: *mut Object = msg_send![class!(NSWorkspace), sharedWorkspace];
        for (i, f) in files.iter().take(12).enumerate() {
            let path = std::ffi::CString::new(f.as_str()).unwrap_or_default();
            let ns_path: *mut Object = msg_send![class!(NSString), stringWithUTF8String: path.as_ptr()];
            let url: *mut Object = msg_send![class!(NSURL), fileURLWithPath: ns_path];
            if url.is_null() {
                continue;
            }
            let image: *mut Object = match thumb.filter(|_| i == 0) {
                Some(t) => {
                    let tp = std::ffi::CString::new(t.to_string_lossy().as_bytes()).unwrap_or_default();
                    let tn: *mut Object = msg_send![class!(NSString), stringWithUTF8String: tp.as_ptr()];
                    let im: *mut Object = msg_send![class!(NSImage), alloc];
                    let im: *mut Object = msg_send![im, initWithContentsOfFile: tn];
                    if im.is_null() { msg_send![ws, iconForFile: ns_path] } else { msg_send![im, autorelease] }
                }
                None => msg_send![ws, iconForFile: ns_path],
            };
            // Drag image: thumbnails keep their aspect ratio.
            let (mut w, mut h) = (84., 84.);
            if !image.is_null() {
                let s: NSSize = msg_send![image, size];
                if s.w > 0. && s.h > 0. {
                    let k = 120. / s.w.max(s.h);
                    (w, h) = ((s.w * k).max(24.), (s.h * k).max(24.));
                }
            }
            let item: *mut Object = msg_send![class!(NSDraggingItem), alloc];
            let item: *mut Object = msg_send![item, initWithPasteboardWriter: url];
            let off = i as f64 * 8.;
            let frame = NSRect { o: NSPoint { x: at.x - w / 2. + off, y: at.y - h / 2. - off }, s: NSSize { w, h } };
            let _: () = msg_send![item, setDraggingFrame: frame contents: image];
            let _: () = msg_send![items, addObject: item];
            let _: () = msg_send![item, release];
        }
        let n: usize = msg_send![items, count];
        if n == 0 {
            return false;
        }
        DRAGGING.store(true, Ordering::Relaxed);
        let session: *mut Object = msg_send![view, beginDraggingSessionWithItems: items event: event source: source];
        if session.is_null() {
            DRAGGING.store(false, Ordering::Relaxed);
            return false;
        }
        let _: () = msg_send![session, setAnimatesToStartingPositionsOnCancelOrFail: YES];
        true
    }
}

// ---- view -----------------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Favorites,
    All,
    Text,
    Links,
    Colors,
    Images,
    Files,
}

const TABS: [Tab; 7] = [Tab::Favorites, Tab::All, Tab::Text, Tab::Links, Tab::Colors, Tab::Images, Tab::Files];

impl Tab {
    fn label(self) -> &'static str {
        match self {
            Tab::Favorites => "Favoritos",
            Tab::All => "Historial",
            Tab::Text => "Texto",
            Tab::Links => "Links",
            Tab::Colors => "Colores",
            Tab::Images => "Imágenes",
            Tab::Files => "Archivos",
        }
    }

    fn keeps(self, c: &Clip) -> bool {
        match self {
            Tab::Favorites => c.pinned,
            Tab::All => true,
            Tab::Text => c.kind == Kind::Text,
            Tab::Links => c.kind == Kind::Link,
            Tab::Colors => c.kind == Kind::Color,
            Tab::Images => c.kind == Kind::Image || c.image_path().is_some(),
            Tab::Files => c.kind == Kind::File,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Opening,
    Open,
    Closing,
}

#[derive(Clone, Copy)]
struct Geometry {
    ns_window: usize,
    /// Notch center x and screen top (AppKit coordinates).
    center: f64,
    top: f64,
    notch_w: f32,
    notch_h: f32,
    shelf_h: f32,
}

type AfterClose = Box<dyn FnOnce(&mut App)>;

pub struct Shelf {
    history: Entity<History>,
    search: Entity<TextInput>,
    tab: Tab,
    selected: usize,
    geo: Geometry,
    prev_app: Option<i32>,
    phase: Phase,
    phase_start: Instant,
    after_close: Option<AfterClose>,
    closed: bool,
    preview: bool,
    preview_start: Instant,
    /// The window is sized for the preview.
    tall: bool,
    scroll: ScrollHandle,
    drag_from: Option<Point<Pixels>>,
    suppress_click: bool,
    was_active: bool,
    /// This window's decoded images (RAM + GPU atlas), freed when the shelf closes: gpui's
    /// global cache never evicts, so every image ever shown stayed for the whole session.
    images: Entity<gpui::RetainAllImageCache>,
    /// Card thumbnail per image path: Some(thumb), or None when it can't be made (the original
    /// is shown then). Missing = still being made.
    thumbs: std::collections::HashMap<PathBuf, Option<PathBuf>>,
    thumbs_pending: std::collections::HashSet<PathBuf>,
    _subs: Vec<Subscription>,
}

fn ease_out_cubic(t: f32) -> f32 {
    1. - (1. - t).powi(3)
}

fn ease_out_back(t: f32) -> f32 {
    let c1 = 1.25;
    let c3 = c1 + 1.;
    1. + c3 * (t - 1.).powi(3) + c1 * (t - 1.).powi(2)
}

fn ease_in_cubic(t: f32) -> f32 {
    t * t * t
}

impl Shelf {
    fn new(history: Entity<History>, geo: Geometry, prev_app: Option<i32>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| TextInput::new("Buscar…", cx));
        let me = window.window_handle();
        let weak = cx.entity().downgrade();
        let subs = vec![
            cx.observe(&history, |_, _, cx| cx.notify()),
            cx.subscribe_in(&search, window, |this, _, e, _, cx| match e {
                TextInputEvent::Changed => {
                    this.selected = 0;
                    this.scroll.scroll_to_item(0);
                    cx.notify();
                }
                TextInputEvent::Submit { .. } => this.paste_selected(cx),
                TextInputEvent::Cancel => this.close_then(None, cx),
            }),
            // Clicking another app / window closes it.
            cx.observe_window_activation(window, |this, window, cx| {
                if window.is_window_active() {
                    this.was_active = true;
                } else if this.was_active && !DRAGGING.load(Ordering::Relaxed) {
                    this.close_then(None, cx);
                }
            }),
            // Arrows, Enter, Space… before the search box gets them.
            cx.intercept_keystrokes(move |ev, window, cx| {
                if window.window_handle() != me {
                    return;
                }
                let Some(this) = weak.upgrade() else { return };
                let k = ev.keystroke.clone();
                if this.update(cx, |this, cx| this.on_key(&k, cx)) {
                    cx.stop_propagation();
                }
            }),
        ];
        window.focus(&search.focus_handle(cx));
        Self {
            history,
            search,
            tab: Tab::All,
            selected: 0,
            geo,
            prev_app,
            phase: Phase::Opening,
            phase_start: Instant::now(),
            after_close: None,
            closed: false,
            preview: false,
            preview_start: Instant::now() - Duration::from_secs(5),
            tall: false,
            scroll: ScrollHandle::new(),
            drag_from: None,
            suppress_click: false,
            was_active: false,
            images: gpui::RetainAllImageCache::new(cx),
            thumbs: Default::default(),
            thumbs_pending: Default::default(),
            _subs: subs,
        }
    }

    /// Card thumbnails of the visible image clips: reuse the ones on disk, make the rest in the
    /// background, one at a time. The card shows its plain background until its thumbnail is
    /// ready.
    fn ensure_thumbs(&mut self, visible: &[Clip], cx: &mut Context<Self>) {
        let mut missing = Vec::new();
        for clip in visible {
            let Some(src) = clip.image_path() else { continue };
            if self.thumbs.contains_key(src) || self.thumbs_pending.contains(src) {
                continue;
            }
            match history::cached_thumb(src) {
                Some(t) => {
                    self.thumbs.insert(src.to_path_buf(), Some(t));
                }
                None => {
                    self.thumbs_pending.insert(src.to_path_buf());
                    missing.push(src.to_path_buf());
                }
            }
        }
        if missing.is_empty() {
            return;
        }
        let (tx, mut rx) = unbounded::<(PathBuf, Option<PathBuf>)>();
        cx.background_executor()
            .spawn(async move {
                for src in missing {
                    let thumb = history::make_thumb(&src, (CARD_W * 2.) as u32, (CARD_H * 2.) as u32);
                    if tx.unbounded_send((src, thumb)).is_err() {
                        break;
                    }
                }
            })
            .detach();
        cx.spawn(async move |this, cx| {
            while let Some((src, thumb)) = rx.next().await {
                let alive = this.update(cx, |this, cx| {
                    this.thumbs_pending.remove(&src);
                    this.thumbs.insert(src, thumb);
                    cx.notify();
                });
                if alive.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    /// What a card shows for the image `src`: its thumbnail, the original if no thumbnail can
    /// be made, nothing while it's being made.
    fn card_image(&self, src: &Path) -> Option<PathBuf> {
        match self.thumbs.get(src) {
            Some(Some(t)) => Some(t.clone()),
            Some(None) => Some(src.to_path_buf()),
            None => None,
        }
    }

    fn query(&self, cx: &App) -> String {
        self.search.read(cx).content.trim().to_lowercase()
    }

    fn visible(&self, cx: &App) -> Vec<Clip> {
        let q = self.query(cx);
        self.history
            .read(cx)
            .entries
            .iter()
            .filter(|c| self.tab.keeps(c))
            .filter(|c| q.is_empty() || c.label().to_lowercase().contains(&q) || c.app.to_lowercase().contains(&q))
            .take(SHOWN)
            .cloned()
            .collect()
    }

    fn selected_clip(&self, cx: &App) -> Option<Clip> {
        self.visible(cx).into_iter().nth(self.selected)
    }

    fn select(&mut self, ix: usize, cx: &mut Context<Self>) {
        self.selected = ix;
        self.scroll.scroll_to_item(ix);
        cx.notify();
    }

    fn move_selection(&mut self, delta: isize, cx: &mut Context<Self>) {
        let n = self.visible(cx).len();
        if n == 0 {
            return;
        }
        let ix = (self.selected as isize + delta).clamp(0, n as isize - 1) as usize;
        self.select(ix, cx);
    }

    fn set_tab(&mut self, tab: Tab, cx: &mut Context<Self>) {
        self.tab = tab;
        self.select(0, cx);
    }

    fn cycle_tab(&mut self, delta: isize, cx: &mut Context<Self>) {
        let tabs = self.tabs(cx);
        let i = tabs.iter().position(|(t, _)| *t == self.tab).unwrap_or(1) as isize;
        let next = (i + delta).rem_euclid(tabs.len() as isize) as usize;
        self.set_tab(tabs[next].0, cx);
    }

    /// Tabs with entries (Favorites and History always).
    fn tabs(&self, cx: &App) -> Vec<(Tab, usize)> {
        let entries = &self.history.read(cx).entries;
        TABS.iter().map(|t| (*t, entries.iter().filter(|c| t.keeps(c)).count())).filter(|(t, n)| matches!(t, Tab::Favorites | Tab::All) || *n > 0 || *t == self.tab).collect()
    }

    fn on_key(&mut self, k: &Keystroke, cx: &mut Context<Self>) -> bool {
        if self.phase == Phase::Closing {
            return true;
        }
        let m = &k.modifiers;
        let plain = !m.platform && !m.control && !m.alt;
        let empty = self.search.read(cx).content.is_empty();
        match k.key.as_str() {
            "escape" => {
                if self.preview {
                    self.set_preview(false, cx);
                } else if !empty {
                    self.search.update(cx, |s, cx| s.set_text("", cx));
                } else {
                    self.close_then(None, cx);
                }
            }
            "left" if plain && !m.shift => self.move_selection(-1, cx),
            "right" if plain && !m.shift => self.move_selection(1, cx),
            "down" if plain && !self.preview => self.set_preview(true, cx),
            "up" if plain && self.preview => self.set_preview(false, cx),
            "tab" if plain => self.cycle_tab(if m.shift { -1 } else { 1 }, cx),
            "enter" if plain => self.paste_selected(cx),
            "space" if plain && !m.shift && empty => {
                let on = !self.preview;
                self.set_preview(on, cx);
            }
            "d" if m.platform => {
                if let Some(c) = self.selected_clip(cx) {
                    self.history.update(cx, |h, cx| h.toggle_pin(&c.id, cx));
                }
            }
            "backspace" if m.platform => self.remove_selected(cx),
            key if m.platform && key.len() == 1 && key.as_bytes()[0].is_ascii_digit() && key != "0" => {
                let ix = (key.as_bytes()[0] - b'1') as usize;
                if let Some(c) = self.visible(cx).into_iter().nth(ix) {
                    self.paste(c, cx);
                }
            }
            _ => return false,
        }
        true
    }

    fn remove_selected(&mut self, cx: &mut Context<Self>) {
        if let Some(c) = self.selected_clip(cx) {
            self.history.update(cx, |h, cx| h.remove(&c.id, cx));
            let n = self.visible(cx).len();
            self.selected = self.selected.min(n.saturating_sub(1));
            if n == 0 {
                self.set_preview(false, cx);
            }
            cx.notify();
        }
    }

    fn paste_selected(&mut self, cx: &mut Context<Self>) {
        if let Some(c) = self.selected_clip(cx) {
            self.paste(c, cx);
        }
    }

    /// Close, then paste into the app that was in front.
    fn paste(&mut self, clip: Clip, cx: &mut Context<Self>) {
        let target = self.prev_app;
        self.close_then(Some(Box::new(move |cx| history::paste_clip(&clip, target, cx))), cx);
    }

    fn copy(&mut self, clip: Clip, cx: &mut Context<Self>) {
        history::write_clip(&clip, cx);
        self.close_then(None, cx);
    }

    fn close_then(&mut self, after: Option<AfterClose>, cx: &mut Context<Self>) {
        if self.phase == Phase::Closing {
            return;
        }
        self.phase = Phase::Closing;
        self.phase_start = Instant::now();
        self.after_close = after;
        cx.notify();
    }

    /// Resize the window (top edge fixed) outside the current update, like GPUI does.
    fn set_window_height(&mut self, h: f32, cx: &mut Context<Self>) {
        let win_w = (W + 2. * EAR) as f64;
        let frame = NSRect { o: NSPoint { x: self.geo.center - win_w / 2., y: self.geo.top - h as f64 }, s: NSSize { w: win_w, h: h as f64 } };
        cx.global_mut::<ShelfGlobal>().frame = frame;
        let ns = self.geo.ns_window;
        cx.spawn(async move |_, _| unsafe { set_frame(ns as *mut Object, frame) }).detach();
    }

    fn set_preview(&mut self, on: bool, cx: &mut Context<Self>) {
        if on == self.preview || (on && self.visible(cx).is_empty()) {
            return;
        }
        // Reverse from wherever the running animation is.
        let p = self.preview_progress();
        let done_ms = (1. - p) * PREVIEW_MS;
        self.preview = on;
        self.preview_start = Instant::now() - Duration::from_millis(done_ms as u64);
        if on && !self.tall {
            self.tall = true;
            self.set_window_height(self.geo.shelf_h + GAP + PREVIEW_H + 4., cx);
        }
        cx.notify();
    }

    /// 0 = preview hidden, 1 = shown (linear, before easing).
    fn preview_progress(&self) -> f32 {
        let t = (self.preview_start.elapsed().as_secs_f32() * 1000. / PREVIEW_MS).clamp(0., 1.);
        if self.preview { t } else { 1. - t }
    }

    fn toggle_pin(&mut self, id: &str, cx: &mut Context<Self>) {
        self.history.update(cx, |h, cx| h.toggle_pin(id, cx));
    }

    // ---- mouse on cards / previews ----

    fn on_down(&mut self, e: &MouseDownEvent) {
        self.drag_from = Some(e.position);
        self.suppress_click = false;
    }

    fn on_move(&mut self, e: &MouseMoveEvent, clip: &Clip) {
        let Some(from) = self.drag_from else { return };
        if e.pressed_button != Some(MouseButton::Left) {
            self.drag_from = None;
            return;
        }
        let d = e.position - from;
        if f32::from(d.x).abs() + f32::from(d.y).abs() < 6. {
            return;
        }
        self.drag_from = None;
        if !clip.is_asset() {
            return;
        }
        let thumb = clip.image_path().map(Path::to_path_buf);
        if unsafe { begin_drag(self.geo.ns_window as *mut Object, &clip.files, thumb.as_deref()) } {
            self.suppress_click = true;
        }
    }

    // ---- rendering ----

    fn icon_button(&self, id: impl Into<gpui::ElementId>, icon: &'static str, color: Hsla) -> gpui::Stateful<gpui::Div> {
        div()
            .id(id)
            .size(px(26.))
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .bg(black(0.55))
            .border_1()
            .border_color(white(0.14))
            .hover(|s| s.bg(black(0.8)))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(gpui::svg().path(icon).size(px(13.)).text_color(color))
    }

    fn app_icon(clip: &Clip, side: f32) -> Option<AnyElement> {
        if clip.app_path.is_empty() {
            return None;
        }
        let icon = crate::launcher::ensure_icon(Path::new(&clip.app_path));
        icon.exists().then(|| img(icon).size(px(side)).flex_none().object_fit(ObjectFit::Contain).into_any_element())
    }

    fn file_icon(path: &Path, side: f32) -> AnyElement {
        let icon = crate::launcher::ensure_icon(path);
        if icon.exists() {
            img(icon).size(px(side)).flex_none().object_fit(ObjectFit::Contain).into_any_element()
        } else {
            gpui::svg().path("icons/file.svg").size(px(side * 0.7)).text_color(white(0.7)).into_any_element()
        }
    }

    fn card(&self, ix: usize, clip: &Clip, cx: &mut Context<Self>) -> AnyElement {
        let selected = ix == self.selected;
        let dark_bg = hex(0x1c1c1e);
        let mut card = div()
            .id(("shelf-card", ix))
            .group("shelf-card")
            .relative()
            .flex_none()
            .w(px(CARD_W))
            .h(px(CARD_H))
            .rounded(px(16.))
            .overflow_hidden()
            .cursor_pointer()
            .bg(dark_bg)
            .border_2()
            .border_color(if selected { hex(BLUE) } else { white(0.07) });
        let mut title: Option<String> = None;
        let mut meta: Option<String> = None;
        let mut shade = true;
        match clip.kind {
            Kind::Color => {
                let (r, g, b, a) = history::parse_color(&clip.text).unwrap_or((0, 0, 0, 1.));
                card = card.bg(gpui::Rgba { r: r as f32 / 255., g: g as f32 / 255., b: b as f32 / 255., a });
                title = Some(clip.text.trim().to_string());
            }
            Kind::Link => {
                let url = clip.text.trim();
                let host = url.split("://").nth(1).unwrap_or(url).split('/').next().unwrap_or(url).trim_start_matches("www.").to_string();
                card = card.bg(linear_gradient(160., linear_color_stop(hex(0x1d4ed8), 0.), linear_color_stop(hex(0x0b1533), 1.))).child(
                    div()
                        .absolute()
                        .top(px(12.))
                        .left(px(12.))
                        .right(px(12.))
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .child(div().text_size(px(15.)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(white(0.96)).overflow_hidden().whitespace_nowrap().text_ellipsis().child(host))
                        .child(div().max_h(px(30.)).overflow_hidden().text_size(px(11.)).line_height(px(15.)).text_color(white(0.6)).child(url.chars().take(160).collect::<String>())),
                );
            }
            Kind::Image => {
                if let Some(p) = clip.path().and_then(|p| self.card_image(p)) {
                    card = card.child(img(p).absolute().top_0().left_0().size_full().object_fit(ObjectFit::Cover));
                }
                title = Some("Imagen".into());
                meta = Some(history::fmt_bytes(clip.bytes));
            }
            Kind::File => {
                match clip.image_path() {
                    Some(p) => {
                        if let Some(t) = self.card_image(p) {
                            card = card.child(img(t).absolute().top_0().left_0().size_full().object_fit(ObjectFit::Cover));
                        }
                    }
                    None => {
                        if let Some(p) = clip.path() {
                            card = card.child(div().absolute().top(px(14.)).left_0().right_0().flex().justify_center().child(Self::file_icon(p, 52.)));
                        }
                    }
                }
                title = Some(clip.label());
                if clip.bytes > 0 {
                    meta = Some(history::fmt_bytes(clip.bytes));
                }
            }
            Kind::Text => {
                shade = false;
                let preview: String = clip.text.lines().map(str::trim_end).filter(|l| !l.trim().is_empty()).take(5).map(|l| l.chars().take(120).collect::<String>()).collect::<Vec<_>>().join("\n");
                card = card.child(
                    div()
                        .absolute()
                        .top(px(11.))
                        .left(px(12.))
                        .right(px(12.))
                        .h(px(CARD_H - 46.))
                        .overflow_hidden()
                        .text_size(px(12.5))
                        .line_height(px(17.))
                        .text_color(white(0.92))
                        .child(preview),
                );
                meta = Some(format!("{} car.", clip.text.chars().count()));
            }
        }
        if shade {
            card = card.child(div().absolute().bottom_0().left_0().right_0().h(px(64.)).bg(linear_gradient(180., linear_color_stop(black(0.), 0.), linear_color_stop(black(0.72), 1.))));
        }
        if let Some(t) = title {
            card = card.child(
                div()
                    .absolute()
                    .bottom(px(30.))
                    .left(px(11.))
                    .right(px(11.))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_size(px(13.))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(white(0.97))
                    .child(t),
            );
        }
        card = card.child(
            div()
                .absolute()
                .bottom(px(9.))
                .left(px(10.))
                .right(px(10.))
                .flex()
                .items_center()
                .gap(px(6.))
                .text_size(px(11.))
                .text_color(white(0.72))
                .children(Self::app_icon(clip, 15.))
                .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(history::ago_short(clip.at)))
                .children(meta.map(|m| div().flex_none().text_color(white(0.55)).child(m)))
                .when(ix < 9, |d| d.child(div().flex_none().px(px(5.)).rounded(px(5.)).bg(black(0.45)).text_color(white(0.7)).child(format!("⌘{}", ix + 1)))),
        );
        // Hover actions: preview, favorite, delete.
        let (id1, id2) = (clip.id.clone(), clip.id.clone());
        card = card.child(
            div()
                .absolute()
                .top(px(7.))
                .right(px(7.))
                .flex()
                .gap(px(5.))
                .child(
                    self.icon_button(("shelf-eye", ix), "icons/eye.svg", white(0.95)).invisible().group_hover("shelf-card", |s| s.visible()).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        cx.stop_propagation();
                        let same = this.selected == ix;
                        this.select(ix, cx);
                        this.set_preview(!(same && this.preview), cx);
                    })),
                )
                .child(
                    self.icon_button(("shelf-star", ix), if clip.pinned { "icons/star-fill.svg" } else { "icons/star.svg" }, if clip.pinned { hex(0xffd60a) } else { white(0.95) })
                        .when(!clip.pinned, |d| d.invisible().group_hover("shelf-card", |s| s.visible()))
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            cx.stop_propagation();
                            this.toggle_pin(&id1, cx);
                        })),
                )
                .child(self.icon_button(("shelf-del", ix), "icons/trash.svg", white(0.95)).invisible().group_hover("shelf-card", |s| s.visible()).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    cx.stop_propagation();
                    this.history.update(cx, |h, cx| h.remove(&id2, cx));
                    cx.notify();
                }))),
        );
        let (c1, c2) = (clip.clone(), clip.clone());
        card.on_mouse_down(MouseButton::Left, cx.listener(|this, e: &MouseDownEvent, _, _| this.on_down(e)))
            .on_mouse_move(cx.listener(move |this, e: &MouseMoveEvent, _, _| this.on_move(e, &c1)))
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                if std::mem::take(&mut this.suppress_click) {
                    return;
                }
                this.selected = ix;
                this.paste(c2.clone(), cx);
            }))
            .into_any_element()
    }

    fn chip(&self, tab: Tab, count: usize, cx: &mut Context<Self>) -> AnyElement {
        let on = self.tab == tab;
        let base = div()
            .id(("shelf-tab", tab as usize))
            .h(px(36.))
            .flex()
            .items_center()
            .gap(px(7.))
            .rounded_full()
            .cursor_pointer()
            .bg(if on { white(1.) } else { hex(0x1c1c1e) })
            .when(!on, |d| d.hover(|s| s.bg(hex(0x2a2a2d))))
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.set_tab(tab, cx)));
        let el = if tab == Tab::Favorites {
            base.w(px(36.)).justify_center().child(gpui::svg().path("icons/star-fill.svg").size(px(15.)).text_color(if on { black(0.9) } else { white(0.85) }))
        } else {
            base.px(px(15.))
                .text_size(px(14.))
                .child(div().text_color(if on { black(0.92) } else { white(0.9) }).child(tab.label()))
                .child(div().text_color(if on { black(0.4) } else { white(0.38) }).child(count.to_string()))
        };
        el.into_any_element()
    }

    fn pill(icon: &'static str, label: String) -> AnyElement {
        div()
            .h(px(30.))
            .flex()
            .items_center()
            .gap(px(6.))
            .px(px(11.))
            .rounded_full()
            .bg(hex(0x1c1c1e))
            .text_size(px(12.5))
            .text_color(white(0.85))
            .child(gpui::svg().path(icon).size(px(13.)).text_color(white(0.75)))
            .child(label)
            .into_any_element()
    }

    fn action(&self, id: &'static str, icon: &'static str, label: Option<&'static str>, primary: bool) -> gpui::Stateful<gpui::Div> {
        div()
            .id(id)
            .h(px(30.))
            .flex()
            .items_center()
            .justify_center()
            .gap(px(6.))
            .when(label.is_some(), |d| d.px(px(12.)))
            .when(label.is_none(), |d| d.w(px(30.)))
            .rounded_full()
            .cursor_pointer()
            .bg(if primary { white(1.) } else { hex(0x1c1c1e) })
            .hover(|s| s.bg(if primary { white(0.85) } else { hex(0x2c2c2f) }))
            .text_size(px(12.5))
            .text_color(if primary { black(0.92) } else { white(0.9) })
            .child(gpui::svg().path(icon).size(px(13.)).text_color(if primary { black(0.85) } else { white(0.85) }))
            .children(label)
    }

    fn preview_panel(&self, clip: &Clip, cx: &mut Context<Self>) -> AnyElement {
        let (kind_icon, kind_label) = match clip.kind {
            Kind::Text => ("icons/text.svg", "Texto"),
            Kind::Link => ("icons/link.svg", "Link"),
            Kind::Color => ("icons/palette.svg", "Color"),
            Kind::Image => ("icons/image.svg", "Imagen"),
            Kind::File => ("icons/file.svg", if clip.files.len() > 1 { "Archivos" } else { "Archivo" }),
        };
        let mut pills = vec![Self::pill(kind_icon, kind_label.into())];
        if clip.width > 0 {
            pills.push(Self::pill("icons/expand.svg", format!("{} × {}", clip.width, clip.height)));
        }
        if clip.bytes > 0 {
            pills.push(Self::pill("icons/files.svg", history::fmt_bytes(clip.bytes)));
        }
        if matches!(clip.kind, Kind::Text) {
            let words = clip.text.split_whitespace().count();
            pills.push(Self::pill("icons/text.svg", format!("{} car. · {words} palabras · {} líneas", clip.text.chars().count(), clip.text.lines().count().max(1))));
        }
        if !clip.app.is_empty() {
            pills.push(
                div()
                    .h(px(30.))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .px(px(11.))
                    .rounded_full()
                    .bg(hex(0x1c1c1e))
                    .text_size(px(12.5))
                    .text_color(white(0.85))
                    .children(Self::app_icon(clip, 15.))
                    .child(format!("{} · {}", clip.app, history::ago(clip.at)))
                    .into_any_element(),
            );
        }
        let (p1, p2, p3, p4, p5) = (clip.clone(), clip.clone(), clip.id.clone(), clip.clone(), clip.clone());
        let mut actions = div().flex().items_center().gap(px(6.)).flex_none();
        actions = actions.child(self.action("pv-paste", "icons/clipboard.svg", Some("Pegar"), true).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.paste(p1.clone(), cx))));
        actions = actions.child(self.action("pv-copy", "icons/copy.svg", Some("Copiar"), false).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.copy(p2.clone(), cx))));
        if clip.is_asset() {
            actions = actions.child(self.action("pv-finder", "icons/finder.svg", None, false).on_click(cx.listener(move |_, _: &ClickEvent, _, _| {
                if let Some(p) = p4.path() {
                    history::reveal(p);
                }
            })));
        }
        if matches!(clip.kind, Kind::Link) || clip.is_asset() {
            actions = actions.child(self.action("pv-open", "icons/external.svg", None, false).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                let target = if p5.kind == Kind::Link { p5.text.trim().to_string() } else { p5.files.first().cloned().unwrap_or_default() };
                history::open(&target);
                this.close_then(None, cx);
            })));
        }
        actions = actions.child(
            self.action("pv-star", if clip.pinned { "icons/star-fill.svg" } else { "icons/star.svg" }, None, false).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.toggle_pin(&p3, cx))),
        );
        actions = actions.child(self.action("pv-close", "icons/close.svg", None, false).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.set_preview(false, cx))));
        let header = div().flex().items_center().gap(px(8.)).h(px(32.)).flex_none().child(div().flex().items_center().gap(px(6.)).flex_1().min_w_0().overflow_hidden().children(pills)).child(actions);
        let body = self.preview_body(clip, cx);
        div().size_full().flex().flex_col().gap(px(14.)).p(px(18.)).child(header).child(div().flex_1().min_h_0().child(body)).into_any_element()
    }

    fn preview_body(&self, clip: &Clip, cx: &mut Context<Self>) -> AnyElement {
        match clip.kind {
            Kind::Color => {
                let (r, g, b, a) = history::parse_color(&clip.text).unwrap_or((0, 0, 0, 1.));
                let mut rows = div().flex().flex_col().gap(px(2.));
                let saved = std::iter::once(("Guardado", clip.text.trim().to_string()));
                for (i, (label, value)) in saved.chain(history::color_formats(r, g, b, a)).enumerate() {
                    let pick = Clip { text: value.clone(), kind: Kind::Text, files: Vec::new(), ..clip.clone() };
                    rows = rows.child(
                        div()
                            .id(("pv-color", i))
                            .group("pv-color-row")
                            .flex()
                            .items_center()
                            .gap(px(14.))
                            .px(px(8.))
                            .h(px(26.))
                            .rounded(px(7.))
                            .cursor_pointer()
                            .hover(|s| s.bg(hex(0x1c1c1e)))
                            .font_family(theme::MONO_FONT)
                            .text_size(px(13.))
                            .child(div().w(px(76.)).flex_none().text_color(white(0.45)).child(label))
                            .child(div().flex_1().text_color(white(0.92)).child(value))
                            .child(div().invisible().group_hover("pv-color-row", |s| s.visible()).text_size(px(11.)).font_family(theme::UI_FONT).text_color(white(0.5)).child("clic para pegar"))
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.paste(pick.clone(), cx))),
                    );
                }
                div()
                    .size_full()
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .child(div().h(px(148.)).flex_none().rounded(px(16.)).border_1().border_color(white(0.1)).bg(gpui::Rgba { r: r as f32 / 255., g: g as f32 / 255., b: b as f32 / 255., a }))
                    .child(rows)
                    .into_any_element()
            }
            Kind::Image | Kind::File if clip.image_path().is_some() => {
                let path = clip.image_path().map(Path::to_path_buf).unwrap_or_default();
                let name = if clip.kind == Kind::File { clip.label() } else { format!("Imagen copiada de {}", if clip.app.is_empty() { "otra app" } else { &clip.app }) };
                let c1 = clip.clone();
                div()
                    .size_full()
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .child(
                        div()
                            .id("pv-image")
                            .flex_1()
                            .min_h_0()
                            .rounded(px(14.))
                            .overflow_hidden()
                            .bg(hex(0x111113))
                            .cursor_grab()
                            .child(img(path).size_full().object_fit(ObjectFit::Contain))
                            .on_mouse_down(MouseButton::Left, cx.listener(|this, e: &MouseDownEvent, _, _| this.on_down(e)))
                            .on_mouse_move(cx.listener(move |this, e: &MouseMoveEvent, _, _| this.on_move(e, &c1))),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().text_size(px(16.)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(white(0.95)).child(name))
                            .child(div().flex_none().text_size(px(11.5)).text_color(white(0.45)).child("Arrastra la imagen para soltarla en otra app")),
                    )
                    .into_any_element()
            }
            Kind::File => {
                let c1 = clip.clone();
                let mut list = div().flex().flex_col().gap(px(6.));
                for f in clip.files.iter().take(8) {
                    let p = PathBuf::from(f);
                    list = list.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .child(Self::file_icon(&p, 28.))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .min_w_0()
                                    .child(div().text_size(px(14.)).text_color(white(0.95)).overflow_hidden().whitespace_nowrap().text_ellipsis().child(p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()))
                                    .child(div().font_family(theme::MONO_FONT).text_size(px(11.)).text_color(white(0.45)).overflow_hidden().whitespace_nowrap().text_ellipsis().child(f.clone())),
                            ),
                    );
                }
                if clip.files.len() > 8 {
                    list = list.child(div().text_size(px(12.)).text_color(white(0.45)).child(format!("y {} más", clip.files.len() - 8)));
                }
                div()
                    .id("pv-files")
                    .size_full()
                    .flex()
                    .gap(px(20.))
                    .cursor_grab()
                    .child(div().flex_none().w(px(150.)).h(px(150.)).rounded(px(18.)).bg(hex(0x161618)).flex().items_center().justify_center().children(clip.path().map(|p| Self::file_icon(p, 96.))))
                    .child(div().flex_1().min_w_0().flex().flex_col().gap(px(10.)).child(list).child(div().text_size(px(11.5)).text_color(white(0.45)).child("Arrastra para soltar los archivos en otra app")))
                    .on_mouse_down(MouseButton::Left, cx.listener(|this, e: &MouseDownEvent, _, _| this.on_down(e)))
                    .on_mouse_move(cx.listener(move |this, e: &MouseMoveEvent, _, _| this.on_move(e, &c1)))
                    .into_any_element()
            }
            Kind::Link => {
                let url = clip.text.trim().to_string();
                let host = url.split("://").nth(1).unwrap_or(&url).split('/').next().unwrap_or(&url).trim_start_matches("www.").to_string();
                div()
                    .size_full()
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .child(
                        div()
                            .h(px(130.))
                            .flex_none()
                            .rounded(px(16.))
                            .bg(linear_gradient(160., linear_color_stop(hex(0x1d4ed8), 0.), linear_color_stop(hex(0x0b1533), 1.)))
                            .flex()
                            .items_center()
                            .px(px(24.))
                            .gap(px(14.))
                            .child(gpui::svg().path("icons/link.svg").size(px(30.)).text_color(white(0.9)))
                            .child(div().text_size(px(26.)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(white(0.97)).child(host)),
                    )
                    .child(div().id("pv-url").flex_1().min_h_0().overflow_y_scroll().font_family(theme::MONO_FONT).text_size(px(12.5)).line_height(px(19.)).text_color(white(0.8)).child(url))
                    .into_any_element()
            }
            Kind::Text => {
                let text: String = clip.text.chars().take(20_000).collect();
                div()
                    .id("pv-text")
                    .size_full()
                    .overflow_y_scroll()
                    .rounded(px(14.))
                    .bg(hex(0x111113))
                    .p(px(14.))
                    .font_family(theme::MONO_FONT)
                    .text_size(px(12.5))
                    .line_height(px(19.))
                    .text_color(white(0.9))
                    .child(text)
                    .into_any_element()
            }
            Kind::Image => div().into_any_element(),
        }
    }

    fn shelf_content(&self, visible: &[Clip], cx: &mut Context<Self>) -> AnyElement {
        let tabs = self.tabs(cx);
        let mut chips = div().flex().items_center().gap(px(8.)).h(px(36.));
        for (t, n) in tabs {
            chips = chips.child(self.chip(t, n, cx));
        }
        let mut cards = div().id("shelf-cards").flex().gap(px(12.)).px(px(22.)).h(px(CARD_H)).overflow_x_scroll().track_scroll(&self.scroll);
        if visible.is_empty() {
            let q = self.query(cx);
            cards = cards.child(
                div()
                    .w_full()
                    .h_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(14.))
                    .text_color(white(0.45))
                    .child(if !q.is_empty() { "Nada coincide." } else if self.tab == Tab::Favorites { "Sin favoritos: pasa el mouse por una tarjeta y toca la estrella." } else { "Todavía no has copiado nada." }),
            );
        }
        for (ix, c) in visible.iter().enumerate() {
            cards = cards.child(self.card(ix, c, cx));
        }
        let hint = |k: &str, label: &str| div().flex().items_center().gap(px(4.)).child(div().px(px(5.)).rounded(px(4.)).bg(white(0.1)).text_color(white(0.7)).child(k.to_string())).child(label.to_string());
        div()
            .w(px(W))
            .h(px(self.geo.shelf_h))
            .flex()
            .flex_col()
            .pt(px(top_pad(self.geo.notch_h)))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .h(px(40.))
                    .px(px(24.))
                    .child(gpui::svg().path("icons/search.svg").size(px(18.)).flex_none().text_color(white(0.55)))
                    .child(div().flex_1().min_w_0().text_size(px(17.)).text_color(white(0.95)).child(self.search.clone()))
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap(px(10.))
                            .text_size(px(11.))
                            .text_color(white(0.45))
                            .child(hint("←→", "mover"))
                            .child(hint("↵", "pegar"))
                            .child(hint("espacio", "vista previa"))
                            .child(hint("⌘D", "favorito"))
                            .child(hint("⌘⌫", "borrar")),
                    ),
            )
            .child(div().h(px(8.)))
            .child(div().px(px(22.)).child(chips))
            .child(div().h(px(14.)))
            .child(cards)
            .into_any_element()
    }
}

impl Render for Shelf {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ms = self.phase_start.elapsed().as_secs_f32() * 1000.;
        // Shelf shape: width / height easing, content alpha.
        let (ew, eh, alpha) = match self.phase {
            Phase::Opening => {
                let t = (ms / OPEN_MS).clamp(0., 1.);
                if t >= 1. {
                    self.phase = Phase::Open;
                }
                (ease_out_cubic((t / 0.8).min(1.)), ease_out_back(t), ((t - 0.22) / 0.45).clamp(0., 1.))
            }
            Phase::Open => (1., 1., 1.),
            Phase::Closing => {
                let t = (ms / CLOSE_MS).clamp(0., 1.);
                if t >= 1. && !self.closed {
                    self.closed = true;
                    let after = self.after_close.take();
                    cx.defer(move |cx| {
                        remove_window(cx);
                        if let Some(f) = after {
                            f(cx);
                        }
                    });
                }
                let e = 1. - ease_in_cubic(t);
                (e, e, (1. - t * 2.2).clamp(0., 1.))
            }
        };
        let pt = self.preview_progress();
        let pe = ease_out_cubic(pt) * alpha;
        let preview_animating = if self.preview { pt < 1. } else { pt > 0. };
        if !self.preview && pt <= 0. && self.tall && self.phase != Phase::Closing {
            self.tall = false;
            self.set_window_height(self.geo.shelf_h + OVERSHOOT, cx);
        }
        if self.phase != Phase::Open || preview_animating {
            window.request_animation_frame();
        }

        let visible = self.visible(cx);
        self.ensure_thumbs(&visible, cx);
        if self.selected >= visible.len() {
            self.selected = visible.len().saturating_sub(1);
        }
        let win_w = W + 2. * EAR;
        let (nw, nh) = (self.geo.notch_w, self.geo.notch_h);
        let sw = (nw + (W - nw) * ew).max(0.);
        let sh = (nh + (self.geo.shelf_h - nh) * eh).max(0.);
        let left = (win_w - sw) / 2.;
        let radius = (10. + 20. * ew).min(sh / 2.);

        let content = self.shelf_content(&visible, cx);
        let shelf = div()
            .absolute()
            .top_0()
            .left(px(left))
            .w(px(sw))
            .h(px(sh))
            .bg(black(1.))
            .rounded_b(px(radius))
            .overflow_hidden()
            .shadow(vec![gpui::BoxShadow { color: black(0.35 * alpha), offset: point(px(0.), px(10.)), blur_radius: px(30.), spread_radius: px(0.) }])
            .child(div().absolute().top(px(-10. * (1. - ew))).left(px((sw - W) / 2.)).w(px(W)).h(px(self.geo.shelf_h)).opacity(alpha).child(content));
        let ear = |path: &'static str, x: f32| gpui::svg().path(path).absolute().top_0().left(px(x)).size(px(EAR)).text_color(black(1.));

        let mut root = div()
            .image_cache(self.images.clone())
            .id("clip-shelf")
            .size_full()
            .relative()
            .font_family(theme::UI_FONT)
            .text_color(white(0.95))
            .child(ear("icons/notch-ear-l.svg", left - EAR))
            .child(ear("icons/notch-ear-r.svg", left + sw))
            .child(shelf);
        if pe > 0.001 {
            if let Some(clip) = visible.get(self.selected) {
                let panel = self.preview_panel(clip, cx);
                root = root.child(
                    div()
                        .absolute()
                        .top(px(self.geo.shelf_h + GAP - 14. * (1. - pe)))
                        .left(px(EAR))
                        .w(px(W))
                        .h(px(PREVIEW_H))
                        .rounded(px(28.))
                        .bg(black(1.))
                        .border_1()
                        .border_color(white(0.06))
                        .overflow_hidden()
                        .opacity(pe)
                        .child(panel),
                );
            }
        }
        root
    }
}
