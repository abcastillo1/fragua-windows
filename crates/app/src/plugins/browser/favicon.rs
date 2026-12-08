//! Tab icons: the page's `<link rel=icon>` / apple-touch-icon (or `/favicon.ico`), fetched once
//! per host and kept in `<state>/browser/favicons/`: bitmaps scaled to 64 px as PNG, SVG as is
//! (GPUI renders both).

use std::io::Read;
use std::path::PathBuf;
use std::time::Duration;

const MAX_BYTES: u64 = 512 * 1024;
const SIZE: u32 = 64;

fn dir() -> PathBuf {
    super::data_dir().join("favicons")
}

fn file_for(host: &str, ext: &str) -> PathBuf {
    dir().join(format!("{}.{ext}", sha1_smol::Sha1::from(host).digest()))
}

/// The icon already saved for `host`.
pub fn cached(host: &str) -> Option<PathBuf> {
    if host.is_empty() {
        return None;
    }
    ["png", "svg"].into_iter().map(|e| file_for(host, e)).find(|f| f.is_file())
}

/// Tries `candidates` (absolute URLs, best first) and then `/favicon.ico` of `origin`; saves the
/// first one that decodes. Blocking: call from a background thread.
pub fn fetch(host: &str, origin: &str, candidates: &[String]) -> Option<PathBuf> {
    if host.is_empty() {
        return None;
    }
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(8))).build().into();
    let fallback = format!("{}/favicon.ico", origin.trim_end_matches('/'));
    for url in candidates.iter().map(String::as_str).chain(std::iter::once(fallback.as_str())) {
        if !(url.starts_with("https://") || url.starts_with("http://")) {
            continue;
        }
        let Ok(mut resp) = agent.get(url).header("User-Agent", "Mozilla/5.0 (Macintosh) Fragua").call() else { continue };
        let mut buf = Vec::new();
        if resp.body_mut().as_reader().take(MAX_BYTES).read_to_end(&mut buf).is_err() {
            continue;
        }
        let _ = std::fs::create_dir_all(dir());
        let head = String::from_utf8_lossy(&buf[..buf.len().min(1024)]).to_ascii_lowercase();
        if head.contains("<svg") {
            let out = file_for(host, "svg");
            if std::fs::write(&out, &buf).is_ok() {
                return Some(out);
            }
            continue;
        }
        let Ok(img) = image::load_from_memory(&buf) else { continue };
        let img = if img.width() > SIZE || img.height() > SIZE { img.resize(SIZE, SIZE, image::imageops::FilterType::Triangle) } else { img };
        let out = file_for(host, "png");
        if img.save_with_format(&out, image::ImageFormat::Png).is_ok() {
            return Some(out);
        }
    }
    None
}

/// Orders the page's icon links: bitmaps with sizes nearest 64 px first, then SVG.
pub fn rank(links: Vec<(String, String, String)>) -> Vec<String> {
    let mut scored: Vec<(i64, String)> = links
        .into_iter()
        .filter(|(href, _, _)| !href.is_empty())
        .map(|(href, sizes, ty)| {
            let svg = ty.contains("svg") || href.to_ascii_lowercase().split('?').next().unwrap_or("").ends_with(".svg");
            let px = sizes.split_whitespace().filter_map(|s| s.split(['x', 'X']).next()?.parse::<i64>().ok()).max().unwrap_or(32);
            ((px - 64).abs() + if svg { 1000 } else { 0 }, href)
        })
        .collect();
    scored.sort_by_key(|(d, _)| *d);
    scored.into_iter().map(|(_, h)| h).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranks_icons_near_64px() {
        let r = rank(vec![
            ("https://a/i16.png".into(), "16x16".into(), "image/png".into()),
            ("https://a/i.svg".into(), "any".into(), "image/svg+xml".into()),
            ("https://a/touch.png".into(), "180x180".into(), "".into()),
            ("https://a/i64.png".into(), "64x64".into(), "image/png".into()),
        ]);
        assert_eq!(r, vec!["https://a/i64.png", "https://a/i16.png", "https://a/touch.png", "https://a/i.svg"]);
    }
}
