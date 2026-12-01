//! Non-macOS stand-in for `pdf_view.rs` (PDFKit). Shows a placeholder instead of the pages.
//! TODO Windows: Windows.Data.Pdf (WinRT) or pdfium for rendering.

use std::path::{Path, PathBuf};

use gpui::{Context, FocusHandle, Render, Window, div, prelude::*};

use crate::theme;

pub struct PdfView {
    pub dirty: bool,
    path: PathBuf,
}

impl PdfView {
    pub fn new(path: PathBuf, _focus: FocusHandle, _cx: &mut Context<Self>) -> Self {
        Self { dirty: false, path }
    }

    pub fn find(&mut self, _q: &str, _back: bool, _fresh: bool, _cx: &mut Context<Self>) -> String {
        String::new()
    }

    pub fn clear_find(&mut self, _cx: &mut Context<Self>) {}

    pub fn undo(&mut self, _cx: &mut Context<Self>) {}

    pub fn save(&mut self, _window: Option<&mut Window>, _cx: &mut Context<Self>) -> Result<(), String> {
        Ok(())
    }
}

impl Render for PdfView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let name = self.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        div()
            .flex_1()
            .flex()
            .items_center()
            .justify_center()
            .text_color(theme::rgb(theme::TEXT_MUTED))
            .child(format!("{name}: PDF preview is not available on this OS yet."))
    }
}

/// No PDF renderer yet: chat previews fall back to the generic file card.
pub fn first_page_jpeg(_src: &Path, _dest: &Path, _width: u32, _aspect: f32) -> Option<()> {
    None
}
