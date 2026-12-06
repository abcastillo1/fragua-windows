//! Text the mouse can select and Ctrl/Cmd+C copies, for read-only pages (the Claude chat).
//! A drag can cross blocks (paragraphs, list items, cards): every [`SelectableText`] painted
//! registers its layout, and the selection is two points (block, byte index) ordered by where
//! the blocks sit on screen. Double click selects a word, triple click the block. Links inside
//! the text still open on a plain click.
//!
//! Each view (one chat page's log) has its own blocks and selection, keyed by the view that
//! paints them: two chats never share ids, highlights or Ctrl+C.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;

use gpui::{
    App, Bounds, CursorStyle, DispatchPhase, Element, ElementId, EntityId, GlobalElementId, Hitbox, HitboxBehavior, InspectorElementId, IntoElement, LayoutId, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, Pixels, Point, SharedString, StyledText, TextLayout, Window, fill, point, px,
};

use crate::theme;

type OnClick = Rc<dyn Fn(usize, &mut Window, &mut App)>;

struct Block {
    bounds: Bounds<Pixels>,
    layout: TextLayout,
    text: SharedString,
    hitbox: Hitbox,
}

#[derive(Default)]
struct State {
    blocks: HashMap<SharedString, Block>,
    /// Block ids in reading order, computed once per frame (None: blocks changed).
    order: Option<Rc<Vec<SharedString>>>,
    anchor: Option<(SharedString, usize)>,
    head: Option<(SharedString, usize)>,
    dragging: bool,
    /// Where the button went down (a click without a drag may open a link).
    down: Option<(SharedString, usize)>,
    last_event: Option<(u8, Point<Pixels>, usize)>,
}

thread_local! {
    static STATES: RefCell<HashMap<EntityId, State>> = RefCell::new(HashMap::new());
}

fn with_state<R>(view: EntityId, f: impl FnOnce(&mut State) -> R) -> R {
    STATES.with_borrow_mut(|m| f(m.entry(view).or_default()))
}

/// Call at the start of rendering `view` (the page that holds the text): its blocks register
/// again as they are painted (removed messages don't linger).
pub fn begin_frame(view: EntityId) {
    with_state(view, |s| {
        s.blocks.clear();
        s.order = None;
    });
}

/// Drop `view`'s selection (its content was replaced: a new conversation, a loaded session).
pub fn reset(view: EntityId) {
    with_state(view, |s| {
        s.anchor = None;
        s.head = None;
        s.down = None;
        s.dragging = false;
    });
}

/// Forget `view` (its page closed).
pub fn remove(view: EntityId) {
    STATES.with_borrow_mut(|m| m.remove(&view));
}

/// Whether the mouse is over `view`'s selectable text (and not over something drawn above it).
pub fn hovered(view: EntityId, window: &Window) -> bool {
    with_state(view, |s| s.blocks.values().any(|b| b.hitbox.is_hovered(window)))
}

/// While a selection is dragged with the mouse above or below `viewport`: how far to scroll
/// this frame (positive = down; faster the farther out), moving the selection's end to the
/// mouse. None when not dragging or inside.
pub fn autoscroll(view: EntityId, viewport: Bounds<Pixels>, mouse: Point<Pixels>) -> Option<f32> {
    with_state(view, |s| {
        if !s.dragging {
            return None;
        }
        let out = if mouse.y < viewport.top() {
            f32::from(mouse.y - viewport.top())
        } else if mouse.y > viewport.bottom() {
            f32::from(mouse.y - viewport.bottom())
        } else {
            return None;
        };
        if let Some(head) = s.locate(mouse) {
            s.head = Some(head);
        }
        Some((out / 3.).clamp(-40., 40.))
    })
}

/// `view`'s selected text, if any.
pub fn selected_text(view: EntityId) -> Option<String> {
    with_state(view, |s| {
        let order = s.order();
        let ((a, ai), (b, bi)) = s.span()?;
        let mut out = Vec::new();
        for (o, id) in order.iter().enumerate().take(b + 1).skip(a) {
            let block = &s.blocks[id];
            let start = if o == a { ai } else { 0 };
            let end = if o == b { bi } else { block.text.len() };
            if let Some(t) = block.text.get(start.min(end)..end) {
                out.push(t.to_string());
            }
        }
        let text = out.join("\n");
        (!text.is_empty()).then_some(text)
    })
}

impl State {
    /// Block ids in reading order (top to bottom, then left to right).
    fn order(&mut self) -> Rc<Vec<SharedString>> {
        if let Some(o) = &self.order {
            return o.clone();
        }
        let mut ids: Vec<&SharedString> = self.blocks.keys().collect();
        ids.sort_by(|a, b| {
            let (a, b) = (&self.blocks[*a].bounds, &self.blocks[*b].bounds);
            a.top().partial_cmp(&b.top()).unwrap_or(std::cmp::Ordering::Equal).then(a.left().partial_cmp(&b.left()).unwrap_or(std::cmp::Ordering::Equal))
        });
        let o = Rc::new(ids.into_iter().cloned().collect::<Vec<_>>());
        self.order = Some(o.clone());
        o
    }

    /// The selection as (block position, index) pairs, start first; None when empty.
    fn span(&mut self) -> Option<((usize, usize), (usize, usize))> {
        // Nothing selected: don't sort anything (this runs for every block painted).
        self.anchor.as_ref()?;
        let order = self.order();
        let (a, ai) = self.anchor.as_ref()?;
        let (h, hi) = self.head.as_ref()?;
        let ao = order.iter().position(|id| id == a)?;
        let ho = order.iter().position(|id| id == h)?;
        let (s, e) = if (ao, *ai) <= (ho, *hi) { ((ao, *ai), (ho, *hi)) } else { ((ho, *hi), (ao, *ai)) };
        (s != e).then_some((s, e))
    }

    fn range_in(&mut self, id: &SharedString) -> Option<Range<usize>> {
        let ((a, ai), (b, bi)) = self.span()?;
        let order = self.order();
        let o = order.iter().position(|x| x == id)?;
        if o < a || o > b {
            return None;
        }
        let len = self.blocks.get(id)?.text.len();
        let r = if o == a { ai } else { 0 }..if o == b { bi } else { len };
        (r.start < r.end).then_some(r)
    }

    /// The block and index the mouse at `pos` points to while dragging: the block under it, else
    /// the nearest one in reading order.
    fn locate(&mut self, pos: Point<Pixels>) -> Option<(SharedString, usize)> {
        let order = self.order();
        let under = order.iter().find(|id| self.blocks[*id].bounds.contains(&pos));
        let row = || {
            order
                .iter()
                .filter(|id| {
                    let b = &self.blocks[*id].bounds;
                    pos.y >= b.top() && pos.y <= b.bottom()
                })
                .min_by(|a, b| {
                    let d = |id: &SharedString| {
                        let r = &self.blocks[id].bounds;
                        if pos.x < r.left() { r.left() - pos.x } else if pos.x > r.right() { pos.x - r.right() } else { px(0.) }
                    };
                    d(a).partial_cmp(&d(b)).unwrap_or(std::cmp::Ordering::Equal)
                })
        };
        let above = || order.iter().rev().find(|id| self.blocks[*id].bounds.top() <= pos.y);
        let id = under.or_else(row).or_else(above).or_else(|| order.first())?;
        let b = &self.blocks[id];
        let ix = match b.layout.index_for_position(pos) {
            Ok(i) | Err(i) => i,
        };
        Some((id.clone(), ix.min(b.text.len())))
    }
}

fn word_at(text: &str, ix: usize) -> Range<usize> {
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    let mut start = ix.min(text.len());
    while !text.is_char_boundary(start) {
        start -= 1;
    }
    match text[start..].chars().next() {
        // Not on a word: the single character.
        Some(c) if !is_word(c) => return start..start + c.len_utf8(),
        // At the end: the word before.
        None if start > 0 => return word_at(text, start - 1),
        None => return start..start,
        _ => {}
    }
    let mut end = start;
    for (i, c) in text[start..].char_indices() {
        if !is_word(c) {
            end = start + i;
            break;
        }
        end = start + i + c.len_utf8();
    }
    for (i, c) in text[..start].char_indices().rev() {
        if !is_word(c) {
            break;
        }
        start = i;
    }
    start..end
}

/// Selectable text. `id` must be unique on the page (it names the block in the selection).
pub struct SelectableText {
    id: SharedString,
    text: StyledText,
    raw: SharedString,
    links: Vec<Range<usize>>,
    on_click: Option<OnClick>,
}

impl SelectableText {
    pub fn new(id: impl Into<SharedString>, text: impl Into<SharedString>, styled: impl FnOnce(SharedString) -> StyledText) -> Self {
        let raw: SharedString = text.into();
        Self { id: id.into(), text: styled(raw.clone()), raw, links: Vec::new(), on_click: None }
    }

    pub fn plain(id: impl Into<SharedString>, text: impl Into<SharedString>) -> Self {
        Self::new(id, text, StyledText::new)
    }

    /// `ranges` open with `f(index of the range)` on a click (no drag).
    pub fn on_click(mut self, ranges: Vec<Range<usize>>, f: impl Fn(usize, &mut Window, &mut App) + 'static) -> Self {
        self.links = ranges;
        self.on_click = Some(Rc::new(f));
        self
    }
}

impl IntoElement for SelectableText {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}

impl Element for SelectableText {
    type RequestLayoutState = ();
    type PrepaintState = Hitbox;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(&mut self, _: Option<&GlobalElementId>, inspector_id: Option<&InspectorElementId>, window: &mut Window, cx: &mut App) -> (LayoutId, ()) {
        self.text.request_layout(None, inspector_id, window, cx)
    }

    fn prepaint(&mut self, _: Option<&GlobalElementId>, inspector_id: Option<&InspectorElementId>, bounds: Bounds<Pixels>, state: &mut (), window: &mut Window, cx: &mut App) -> Hitbox {
        self.text.prepaint(None, inspector_id, bounds, state, window, cx);
        let view = window.current_view();
        let layout = self.text.layout().clone();
        let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);
        with_state(view, |s| {
            s.blocks.insert(self.id.clone(), Block { bounds, layout, text: self.raw.clone(), hitbox: hitbox.clone() });
            s.order = None;
        });
        hitbox
    }

    fn paint(&mut self, _: Option<&GlobalElementId>, inspector_id: Option<&InspectorElementId>, bounds: Bounds<Pixels>, state: &mut (), hitbox: &mut Hitbox, window: &mut Window, cx: &mut App) {
        let layout = self.text.layout().clone();
        let view = window.current_view();
        // Selection behind the glyphs.
        let range = with_state(view, |s| s.range_in(&self.id));
        if let Some(r) = range {
            let lh = layout.line_height();
            let color = theme::rgb(theme::SELECTION);
            if let (Some(a), Some(b)) = (layout.position_for_index(r.start), layout.position_for_index(r.end)) {
                // Selected line breaks reach the right edge, like an editor.
                let b_x = if r.end == self.raw.len() && r.end > r.start && b.y > a.y { bounds.right() } else { b.x };
                if (b.y - a.y).abs() < px(1.) {
                    window.paint_quad(fill(Bounds::from_corners(a, point(b_x.max(a.x + px(3.)), a.y + lh)), color));
                } else {
                    window.paint_quad(fill(Bounds::from_corners(a, point(bounds.right(), a.y + lh)), color));
                    if b.y > a.y + lh {
                        window.paint_quad(fill(Bounds::from_corners(point(bounds.left(), a.y + lh), point(bounds.right(), b.y)), color));
                    }
                    window.paint_quad(fill(Bounds::from_corners(point(bounds.left(), b.y), point(b_x, b.y + lh)), color));
                }
            }
        }
        self.text.paint(None, inspector_id, bounds, state, &mut (), window, cx);

        let over_link = hitbox.is_hovered(window)
            && layout.index_for_position(window.mouse_position()).ok().is_some_and(|ix| self.links.iter().any(|r| r.contains(&ix)));
        window.set_cursor_style(if over_link { CursorStyle::PointingHand } else { CursorStyle::IBeam }, hitbox);

        let id = self.id.clone();
        window.on_mouse_event(move |e: &MouseDownEvent, phase, window, cx| {
            if phase != DispatchPhase::Bubble || e.button != MouseButton::Left {
                return;
            }
            let changed = with_state(view, |s| {
                if s.last_event == Some((0, e.position, e.click_count)) {
                    return false;
                }
                s.last_event = Some((0, e.position, e.click_count));
                // The hitbox, not the bounds: text scrolled under the composer or a menu isn't hit.
                let Some((hit, ix)) = s.blocks.iter().find(|(_, b)| b.hitbox.is_hovered(window)).map(|(k, b)| {
                    let ix = match b.layout.index_for_position(e.position) {
                        Ok(i) | Err(i) => i,
                    };
                    (k.clone(), ix.min(b.text.len()))
                }) else {
                    let had = s.anchor.take().is_some();
                    s.head = None;
                    s.down = None;
                    return had;
                };
                let text = s.blocks[&hit].text.clone();
                s.down = Some((hit.clone(), ix));
                match e.click_count {
                    1 if e.modifiers.shift && s.anchor.is_some() => s.head = Some((hit, ix)),
                    1 => {
                        s.anchor = Some((hit.clone(), ix));
                        s.head = Some((hit, ix));
                    }
                    2 => {
                        let w = word_at(&text, ix);
                        s.anchor = Some((hit.clone(), w.start));
                        s.head = Some((hit, w.end));
                    }
                    _ => {
                        s.anchor = Some((hit.clone(), 0));
                        s.head = Some((hit, text.len()));
                    }
                }
                s.dragging = e.click_count == 1;
                true
            });
            if changed {
                cx.notify(view);
                window.refresh();
            }
        });
        window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, cx| {
            if phase != DispatchPhase::Bubble {
                return;
            }
            let changed = with_state(view, |s| {
                if !s.dragging || s.last_event == Some((1, e.position, 0)) {
                    return false;
                }
                if e.pressed_button != Some(MouseButton::Left) {
                    s.dragging = false;
                    return false;
                }
                s.last_event = Some((1, e.position, 0));
                let Some(head) = s.locate(e.position) else { return false };
                if s.head.as_ref() == Some(&head) {
                    return false;
                }
                s.head = Some(head);
                true
            });
            if changed {
                cx.notify(view);
                window.refresh();
            }
        });
        let links = std::mem::take(&mut self.links);
        let on_click = self.on_click.take();
        let hitbox = hitbox.clone();
        window.on_mouse_event(move |e: &MouseUpEvent, phase, window, cx| {
            if phase != DispatchPhase::Bubble || e.button != MouseButton::Left {
                return;
            }
            let (down, empty) = with_state(view, |s| {
                s.dragging = false;
                s.last_event = None;
                let empty = s.span().is_none();
                (s.down.clone(), empty)
            });
            // A click (no drag) on a link opens it.
            if let (Some(f), Some((block, ix)), true) = (&on_click, down, empty)
                && block == id
                && hitbox.is_hovered(window)
                && let Some(n) = links.iter().position(|r| r.contains(&ix))
                && layout.index_for_position(e.position).ok().is_some_and(|i| links[n].contains(&i))
            {
                f(n, window, cx);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::word_at;

    #[test]
    fn words_and_punctuation() {
        let t = "hola, mundo_feliz ñandú";
        assert_eq!(&t[word_at(t, 1)], "hola");
        assert_eq!(&t[word_at(t, 4)], ",");
        assert_eq!(&t[word_at(t, 10)], "mundo_feliz");
        assert_eq!(&t[word_at(t, t.len() - 1)], "ñandú");
    }
}
