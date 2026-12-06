//! A vertical scrollbar for a `div` scrolled with a [`ScrollHandle`] (the Claude chat): the
//! thumb can be dragged, a click on the track jumps there. Also scrolls by itself while a text
//! selection is dragged above or below the view (see `selectable_text::autoscroll`).

use std::cell::Cell;
use std::rc::Rc;

use gpui::{Bounds, CursorStyle, DispatchPhase, Hitbox, HitboxBehavior, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, ScrollHandle, canvas, fill, point, prelude::*, px, size};

use crate::theme;

pub const WIDTH: f32 = 10.;

/// Where the thumb was grabbed (pointer y minus thumb top) while it is dragged.
pub type Drag = Rc<Cell<Option<f32>>>;

/// Scroll `handle` by `dy` (positive = down), within its range.
pub fn scroll_by(handle: &ScrollHandle, dy: f32) {
    let max = f32::from(handle.max_offset().height);
    let y = (f32::from(handle.offset().y) - dy).clamp(-max, 0.);
    handle.set_offset(point(handle.offset().x, px(y)));
}

/// Thumb geometry in `track`: (top, height), or None when everything fits.
fn thumb(handle: &ScrollHandle, track: Bounds<Pixels>) -> Option<(f32, f32)> {
    let h = f32::from(track.size.height);
    let max = f32::from(handle.max_offset().height);
    if max <= 0.5 || h <= 0. {
        return None;
    }
    let len = (h * h / (h + max)).clamp(24_f32.min(h), h);
    let off = (-f32::from(handle.offset().y)).clamp(0., max);
    Some(((h - len) * off / max, len))
}

/// The bar, to place absolutely on the right edge of the scrolled area.
pub fn scroll_bar(handle: ScrollHandle, drag: Drag) -> impl IntoElement {
    canvas(
        |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::BlockMouse),
        move |bounds, hitbox: Hitbox, window, _cx| {
            let view = window.current_view();
            // A text selection dragged past the top or bottom edge keeps scrolling.
            if let Some(dy) = crate::selectable_text::autoscroll(view, handle.bounds(), window.mouse_position()) {
                scroll_by(&handle, dy);
                window.request_animation_frame();
            }
            let Some((top, len)) = thumb(&handle, bounds) else { return };
            let active = drag.get().is_some() || hitbox.is_hovered(window);
            let t = Bounds::new(point(bounds.left() + px(2.), bounds.top() + px(top)), size(bounds.size.width - px(4.), px(len)));
            let mut color = theme::rgb(theme::TEXT_FAINT);
            color.a = if active { 0.55 } else { 0.3 };
            window.paint_quad(fill(t, color).corner_radii(px(3.)));
            window.set_cursor_style(CursorStyle::Arrow, &hitbox);

            let (h2, d2, hb) = (handle.clone(), drag.clone(), hitbox.clone());
            window.on_mouse_event(move |e: &MouseDownEvent, phase, window, cx| {
                if phase != DispatchPhase::Bubble || e.button != MouseButton::Left || !hb.is_hovered(window) {
                    return;
                }
                let Some((top, len)) = thumb(&h2, bounds) else { return };
                let y = f32::from(e.position.y - bounds.top());
                if y >= top && y <= top + len {
                    d2.set(Some(y - top));
                } else {
                    // On the track: jump so the thumb's middle is under the pointer, then drag.
                    d2.set(Some(len / 2.));
                    jump(&h2, bounds, y - len / 2., len);
                }
                cx.stop_propagation();
                cx.notify(view);
            });
            let (h3, d3) = (handle.clone(), drag.clone());
            window.on_mouse_event(move |e: &MouseMoveEvent, phase, _window, cx| {
                let Some(grab) = d3.get() else { return };
                if phase != DispatchPhase::Bubble {
                    return;
                }
                if e.pressed_button != Some(MouseButton::Left) {
                    d3.set(None);
                    return;
                }
                let Some((_, len)) = thumb(&h3, bounds) else { return };
                jump(&h3, bounds, f32::from(e.position.y - bounds.top()) - grab, len);
                cx.notify(view);
            });
            let d4 = drag.clone();
            window.on_mouse_event(move |e: &MouseUpEvent, _phase, _window, cx| {
                if e.button == MouseButton::Left && d4.take().is_some() {
                    cx.notify(view);
                }
            });
        },
    )
    .absolute()
    .top_0()
    .bottom_0()
    .right_0()
    .w(px(WIDTH))
}

/// Put the thumb's top at `top` (px within the track).
fn jump(handle: &ScrollHandle, track: Bounds<Pixels>, top: f32, len: f32) {
    let room = f32::from(track.size.height) - len;
    if room <= 0. {
        return;
    }
    let max = f32::from(handle.max_offset().height);
    let frac = (top / room).clamp(0., 1.);
    handle.set_offset(point(handle.offset().x, px(-max * frac)));
}
