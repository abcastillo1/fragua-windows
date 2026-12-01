//! Windows PDF viewer: pages rendered with `Windows.Data.Pdf` (see `win/pdf.rs`) on a
//! background thread, one after another, and shown in a scrolling column. Read-only for now:
//! find, annotations and page edits are macOS (PDFKit) features.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use gpui::{Context, FocusHandle, Image, ImageFormat, Render, ScrollHandle, Window, div, img, prelude::*, px};

use crate::theme;
use crate::winpdf::Doc;

/// Rendered width in pixels (sharp on 2× displays at the shown width).
const RENDER_W: u32 = 1640;
/// Shown width in logical pixels.
const SHOW_W: f32 = 820.;

pub struct PdfView {
    pub dirty: bool,
    path: PathBuf,
    /// (width, height) in points, one per page, once the document is open.
    sizes: Vec<(f32, f32)>,
    pages: Vec<Option<Arc<Image>>>,
    error: Option<String>,
    scroll: ScrollHandle,
}

impl PdfView {
    pub fn new(path: PathBuf, _focus: FocusHandle, cx: &mut Context<Self>) -> Self {
        let p = path.clone();
        cx.spawn(async move |this, cx| {
            let opened = cx
                .background_executor()
                .spawn(async move {
                    let doc = Doc::open(&p)?;
                    let sizes: Vec<(f32, f32)> = (0..doc.page_count()).map(|i| doc.page_size(i).unwrap_or((612., 792.))).collect();
                    Ok::<_, String>((Arc::new(Mutex::new(doc)), sizes))
                })
                .await;
            let (doc, sizes) = match opened {
                Ok(v) => v,
                Err(e) => {
                    let _ = this.update(cx, |this, cx| {
                        this.error = Some(e);
                        cx.notify();
                    });
                    return;
                }
            };
            let n = sizes.len();
            if this
                .update(cx, |this, cx| {
                    this.sizes = sizes;
                    this.pages = vec![None; n];
                    cx.notify();
                })
                .is_err()
            {
                return;
            }
            for i in 0..n {
                let d = doc.clone();
                let png = cx.background_executor().spawn(async move { d.lock().ok()?.render_png(i as u32, RENDER_W).ok() }).await;
                let alive = this.update(cx, |this, cx| {
                    if let Some(png) = png {
                        this.pages[i] = Some(Arc::new(Image::from_bytes(ImageFormat::Png, png)));
                    }
                    cx.notify();
                });
                if alive.is_err() {
                    return; // view closed
                }
            }
        })
        .detach();
        Self { dirty: false, path, sizes: Vec::new(), pages: Vec::new(), error: None, scroll: ScrollHandle::new() }
    }

    pub fn find(&mut self, _q: &str, _back: bool, _fresh: bool, _cx: &mut Context<Self>) -> String {
        "Find in PDFs isn't available on Windows yet".into()
    }

    pub fn clear_find(&mut self, _cx: &mut Context<Self>) {}

    pub fn undo(&mut self, _cx: &mut Context<Self>) {}

    pub fn save(&mut self, _window: Option<&mut Window>, _cx: &mut Context<Self>) -> Result<(), String> {
        Ok(())
    }
}

impl Render for PdfView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let muted = theme::rgb(theme::TEXT_MUTED);
        if let Some(e) = &self.error {
            let name = self.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            return div().flex_1().flex().items_center().justify_center().text_color(muted).child(format!("{name}: {e}")).into_any_element();
        }
        if self.sizes.is_empty() {
            return div().flex_1().flex().items_center().justify_center().text_color(muted).child("Opening…").into_any_element();
        }
        // Pages fill the pane's width (up to SHOW_W); a rendered page keeps its own aspect
        // ratio, a pending one reserves the page's height at the widest size.
        let pages = self.sizes.iter().zip(&self.pages).enumerate().map(|(i, ((w, h), page))| {
            let mut frame = div().id(("pdf-page", i)).flex_none().w_full().max_w(px(SHOW_W)).bg(gpui::white()).shadow_md();
            // Height follows the width at the page's own proportions.
            frame.style().aspect_ratio = Some(w.max(1.) / h.max(1.));
            match page {
                Some(im) => frame.child(img(im.clone()).size_full()),
                None => frame,
            }
        });
        div()
            .id("pdf-pages")
            .flex_1()
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .bg(theme::rgb(theme::EDITOR_BG))
            .child(div().flex().flex_col().items_center().gap(px(16.)).p(px(16.)).children(pages))
            .into_any_element()
    }
}

/// Top of page 1 rendered `width` px wide and cropped to `aspect` (h / w), saved as JPEG at
/// `dest`. For chat previews; call off the main thread.
pub fn first_page_jpeg(src: &Path, dest: &Path, width: u32, aspect: f32) -> Option<()> {
    let doc = Doc::open(src).ok()?;
    if doc.page_count() == 0 {
        return None;
    }
    let png = doc.render_png(0, width).ok()?;
    let page = image::load_from_memory_with_format(&png, image::ImageFormat::Png).ok()?;
    let h = ((width as f32 * aspect).round() as u32).min(page.height()).max(1);
    let top = page.crop_imm(0, 0, page.width(), h).to_rgb8();
    top.save_with_format(dest, image::ImageFormat::Jpeg).ok()
}
