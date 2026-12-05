//! Images of the live Markdown view: resolve `src` (relative to the document, `~`, `file://`,
//! http/https), load and decode off the UI thread into a GPUI image with its display size.

use std::io::Read;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use gpui::RenderImage;

/// Biggest download / file we decode.
const MAX_BYTES: u64 = 25 * 1024 * 1024;
/// Rasters wider than this are scaled down (the column is ~780 px).
const MAX_PIXELS_W: u32 = 2400;

#[derive(Clone)]
pub enum Loaded {
    Loading,
    /// Image and its natural size in logical pixels.
    Ready(Arc<RenderImage>, f32, f32),
    Failed,
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| s.to_string())
}

/// Cache key: an absolute path or an http(s) URL. `None` for what we can't show (data: URIs…).
pub fn resolve(src: &str, doc_dir: Option<&Path>) -> Option<String> {
    let src = src.trim();
    if src.starts_with("http://") || src.starts_with("https://") {
        return Some(src.to_string());
    }
    if src.contains("://") || src.starts_with("data:") {
        return src.strip_prefix("file://").map(percent_decode);
    }
    // Drop `#fragment` / `?query` of local paths.
    let path = src.split(['#', '?']).next().unwrap_or(src);
    let path = percent_decode(path);
    let p = if let Some(rest) = path.strip_prefix("~/") {
        std::env::var_os("HOME").map(|h| Path::new(&h).join(rest))?
    } else if Path::new(&path).is_absolute() {
        Path::new(&path).to_path_buf()
    } else {
        doc_dir?.join(&path)
    };
    Some(p.to_string_lossy().into_owned())
}

fn read(key: &str) -> anyhow::Result<Vec<u8>> {
    if key.starts_with("http://") || key.starts_with("https://") {
        let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(15))).build().into();
        let mut resp = agent.get(key).header("User-Agent", "fragua-markdown").call()?;
        let mut buf = Vec::new();
        resp.body_mut().as_reader().take(MAX_BYTES).read_to_end(&mut buf)?;
        return Ok(buf);
    }
    let meta = std::fs::metadata(key)?;
    anyhow::ensure!(meta.len() <= MAX_BYTES, "image too large");
    Ok(std::fs::read(key)?)
}

fn looks_svg(key: &str, bytes: &[u8]) -> bool {
    let path = key.split(['?', '#']).next().unwrap_or(key);
    if path.to_ascii_lowercase().ends_with(".svg") {
        return true;
    }
    let head = String::from_utf8_lossy(&bytes[..bytes.len().min(512)]).to_ascii_lowercase();
    head.contains("<svg")
}

/// Read and decode (blocking: call from a background thread). `svg` rasterizes SVG bytes
/// (GPUI's renderer), returning the image and its natural size.
pub fn load(key: &str, svg: impl FnOnce(&[u8]) -> Option<(Arc<RenderImage>, f32, f32)>) -> Option<(Arc<RenderImage>, f32, f32)> {
    let bytes = read(key).ok()?;
    if looks_svg(key, &bytes) {
        return svg(&bytes);
    }
    let img = image::load_from_memory(&bytes).ok()?;
    let (w, h) = (img.width() as f32, img.height() as f32);
    let img = if img.width() > MAX_PIXELS_W { img.resize(MAX_PIXELS_W, u32::MAX, image::imageops::FilterType::Triangle) } else { img };
    let mut rgba = img.into_rgba8();
    // GPUI wants BGRA.
    for px in rgba.chunks_exact_mut(4) {
        px.swap(0, 2);
    }
    Some((Arc::new(RenderImage::new([image::Frame::new(rgba)])), w, h))
}

/// Display size inside a column `max_w` wide (never upscaled, very tall images capped).
pub fn fit(w: f32, h: f32, max_w: f32, max_h: f32) -> (f32, f32) {
    let s = (max_w / w).min(max_h / h).min(1.);
    ((w * s).max(1.), (h * s).max(1.))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_sources() {
        let dir = Path::new("/repo/docs");
        assert_eq!(resolve("img/a b.png", Some(dir)).as_deref(), Some("/repo/docs/img/a b.png"));
        assert_eq!(resolve("img/a%20b.png#x", Some(dir)).as_deref(), Some("/repo/docs/img/a b.png"));
        assert_eq!(resolve("/abs/x.png", None).as_deref(), Some("/abs/x.png"));
        assert_eq!(resolve("https://x.io/b.svg?s=1", None).as_deref(), Some("https://x.io/b.svg?s=1"));
        assert_eq!(resolve("file:///tmp/a%20b.png", None).as_deref(), Some("/tmp/a b.png"));
        assert_eq!(resolve("data:image/png;base64,AAA", None), None);
        assert_eq!(resolve("rel.png", None), None);
    }

    #[test]
    fn fits_column() {
        assert_eq!(fit(400., 200., 780., 600.), (400., 200.));
        assert_eq!(fit(1560., 400., 780., 600.), (780., 200.));
        assert_eq!(fit(500., 2000., 780., 600.), (150., 600.));
    }
}
