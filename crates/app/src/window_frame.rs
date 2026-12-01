//! The window's title-bar strip. On macOS the system draws the traffic lights over the
//! transparent title bar and the whole strip moves the window. On Windows the app draws the
//! title bar itself, so it adds the minimize / maximize / close buttons (top right) and marks
//! the empty parts of the top bars as drag areas (GPUI maps them to the native caption, so
//! Aero Snap and double-click to maximize work).
//!
//! Drag areas are only the empty spaces: a control area takes the click even under a button.

use gpui::{AnyElement, Div, Window, WindowControlArea, div, prelude::*, px, rgb};

use crate::theme;

/// Width of the caption buttons together (Windows draws them 46 px wide each).
pub const CAPTION_WIDTH: f32 = if cfg!(target_os = "macos") { 0. } else { 46. * 3. };

/// Space left of the sidebar's title for the traffic lights (macOS only).
pub const TRAFFIC_LIGHTS_INSET: f32 = if cfg!(target_os = "macos") { 80. } else { 12. };

/// Empty space in a top bar that moves the window (fills the rest of the bar).
pub fn drag_space() -> Div {
    div().flex_1().min_w(px(8.)).h_full().when(!cfg!(target_os = "macos"), |d| d.window_control_area(WindowControlArea::Drag))
}

/// Minimize / maximize (restore) / close, for the top-right corner. `None` on macOS.
pub fn caption_buttons(window: &Window) -> Option<AnyElement> {
    if cfg!(target_os = "macos") {
        return None;
    }
    // Segoe MDL2 Assets glyphs (in every Windows 10/11): ChromeMinimize, ChromeMaximize,
    // ChromeRestore, ChromeClose.
    let max_glyph = if window.is_maximized() { "\u{E923}" } else { "\u{E922}" };
    let button = |id: &'static str, glyph: &'static str, area: WindowControlArea, hover_bg: u32| {
        div()
            .id(id)
            .w(px(46.))
            .h_full()
            .flex()
            .items_center()
            .justify_center()
            .font_family("Segoe MDL2 Assets")
            .text_size(px(10.))
            .text_color(theme::rgb(theme::TEXT_MUTED))
            .hover(move |s| s.bg(rgb(hover_bg)).text_color(theme::rgb(theme::TEXT)))
            .window_control_area(area)
            .child(glyph)
    };
    Some(
        div()
            .id("caption-buttons")
            // GPUI offers the press to the app before acting on the caption button; the tab
            // bar underneath must not get it, or the button never fires.
            .occlude()
            .absolute()
            .top_0()
            .right_0()
            .h(px(crate::workspace::TOP_BAR_HEIGHT))
            .flex()
            .child(button("caption-min", "\u{E921}", WindowControlArea::Min, theme::HOVER))
            .child(button("caption-max", max_glyph, WindowControlArea::Max, theme::HOVER))
            .child(button("caption-close", "\u{E8BB}", WindowControlArea::Close, 0xc42b1c))
            .into_any_element(),
    )
}
