//! The studio's side panel (marks, AI request, history) as a view of its own, so Fragua can show it as a
//! tab of the right dock next to the terminals.

use gpui::{AnyElement, Context, Entity, IntoElement, Render, Subscription, Window, div};

use super::editor::VideoEditor;

pub struct VideoPanel {
    editor: Entity<VideoEditor>,
    _sub: Subscription,
}

impl VideoPanel {
    pub fn new(editor: Entity<VideoEditor>, cx: &mut Context<Self>) -> Self {
        let _sub = cx.observe(&editor, |_, _, cx| cx.notify());
        Self { editor, _sub }
    }
}

impl Render for VideoPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let editor = self.editor.clone();
        editor.update(cx, |ed, cx| if ed.has_studio() { ed.ai_panel(cx).into_any_element() } else { div().into_any_element() })
    }
}
