//! Markdown for Claude's chat answers (D17): paragraphs that always wrap to the page width,
//! headings, lists, quotes, tables, code blocks that scroll inside themselves, and clickable
//! links: `[text](target)`, `code` spans and bare words that name an existing file open it in a
//! tab; http(s) links open in the browser.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui::{App, FontWeight, HighlightStyle, SharedString, StyledText, Window, div, prelude::*, px};

use crate::theme;

/// What a click on a link does.
#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    File(PathBuf),
    Url(String),
    /// A copy button: `text` goes to the clipboard; `id` is the button (it shows a check).
    Copy { id: SharedString, text: String },
}

thread_local! {
    static COPIED: RefCell<Option<(SharedString, std::time::Instant)>> = const { RefCell::new(None) };
}

/// How long a copy button shows its check after a click.
pub const COPIED_FOR: std::time::Duration = std::time::Duration::from_millis(1500);

pub fn mark_copied(id: SharedString) {
    COPIED.with(|c| *c.borrow_mut() = Some((id, std::time::Instant::now())));
}

fn copied_recently(id: &SharedString) -> bool {
    COPIED.with(|c| c.borrow().as_ref().is_some_and(|(i, at)| i == id && at.elapsed() < COPIED_FOR))
}

/// Copy icon (a check right after a click); `text` goes to the clipboard through `on_open`.
pub fn copy_button(id: SharedString, text: String, tip: &'static str, on_open: &OnOpen) -> gpui::Stateful<gpui::Div> {
    let done = copied_recently(&id);
    let on_open = on_open.clone();
    div()
        .id(id.clone())
        .flex()
        .items_center()
        .justify_center()
        .size(px(24.))
        .rounded(px(5.))
        .cursor_pointer()
        .hover(|s| s.bg(theme::rgb(theme::HOVER)))
        .child(gpui::svg().path(if done { "icons/check.svg" } else { "icons/copy.svg" }).size(px(14.)).text_color(theme::rgb(if done { 0x98c379 } else { theme::TEXT_MUTED })))
        .tooltip(move |_, cx| cx.new(|_| crate::git_panel::Tooltip(if done { "Copiado" } else { tip })).into())
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            on_open(Target::Copy { id: id.clone(), text: text.clone() }, window, cx);
        })
}

/// Resolves link text to files under the chat's folder, remembering answers (renders happen on
/// every streamed delta; the disk is asked once per distinct text).
pub struct Links {
    base: Option<PathBuf>,
    cache: RefCell<HashMap<String, Option<PathBuf>>>,
}

impl Links {
    /// `base`: folder relative paths are taken from (`None`: remote chat, no file links).
    pub fn new(base: Option<PathBuf>) -> Self {
        Links { base, cache: RefCell::new(HashMap::new()) }
    }

    fn resolve(&self, raw: &str) -> Option<Target> {
        let s = raw.trim().trim_matches(|c| matches!(c, '"' | '\'' | '<' | '>'));
        if s.starts_with("http://") || s.starts_with("https://") {
            return Some(Target::Url(s.to_string()));
        }
        let base = self.base.as_ref()?;
        // `file.rs:42` / `file.rs#L42`: the file part.
        let path_part = s.split('#').next().unwrap_or(s);
        let path_part = match path_part.rsplit_once(':') {
            Some((p, n)) if n.chars().all(|c| c.is_ascii_digit()) && !p.is_empty() && p.len() > 1 => p,
            _ => path_part,
        };
        if path_part.is_empty() || path_part.len() > 300 || path_part.contains('\n') {
            return None;
        }
        if let Some(hit) = self.cache.borrow().get(path_part) {
            return hit.clone().map(Target::File);
        }
        let p = Path::new(path_part);
        let full = if p.is_absolute() { p.to_path_buf() } else { base.join(p) };
        let found = full.is_file().then_some(full);
        self.cache.borrow_mut().insert(path_part.to_string(), found.clone());
        found.map(Target::File)
    }
}

pub type OnOpen = Rc<dyn Fn(Target, &mut Window, &mut App)>;

/// The blocks of `text`; `id` makes element ids unique within the page.
pub fn render(text: &str, links: &Links, id: usize, on_open: &OnOpen) -> Vec<gpui::AnyElement> {
    let mut out = Vec::new();
    let lines: Vec<&str> = text.lines().collect();
    let mut para: Vec<&str> = Vec::new();
    let mut n = 0usize;
    let mut next_id = || {
        n += 1;
        SharedString::from(format!("chat-md-{id}-{n}"))
    };
    let mut i = 0;
    let flush = |para: &mut Vec<&str>, out: &mut Vec<gpui::AnyElement>, eid: SharedString| {
        if !para.is_empty() {
            let joined = para.join(" ");
            out.push(div().w_full().min_w_0().text_size(px(13.5)).line_height(px(21.)).text_color(theme::rgb(theme::TEXT)).child(inline(&joined, links, eid, on_open)).into_any_element());
            para.clear();
        }
    };
    while i < lines.len() {
        let line = lines[i];
        let t = line.trim_end();
        let s = t.trim_start();
        // Code block: scrolls sideways inside itself, never widens the page.
        if s.starts_with("```") {
            flush(&mut para, &mut out, next_id());
            let mut code = Vec::new();
            i += 1;
            while i < lines.len() && !lines[i].trim_start().starts_with("```") {
                code.push(lines[i]);
                i += 1;
            }
            i += 1;
            // Copy button on the block's corner (on hover, like VS Code).
            let group = next_id();
            let copy_id = next_id();
            let copied = copied_recently(&copy_id);
            let copy = copy_button(copy_id, code.join("
"), "Copiar", on_open);
            out.push(
                div()
                    .relative()
                    .w_full()
                    .min_w_0()
                    .group(group.clone())
                    .child(div()
                    .id(next_id())
                    .w_full()
                    .min_w_0()
                    .overflow_x_scroll()
                    .p(px(10.))
                    .rounded(px(6.))
                    .bg(theme::rgb(theme::HOVER))
                    .font_family(theme::MONO_FONT)
                    .text_size(px(12.))
                    .line_height(px(17.))
                    .text_color(theme::rgb(theme::TEXT))
                    .pr(px(34.))
                    .children(code.into_iter().enumerate().map(|(n, l)| {
                        div().whitespace_nowrap().child(crate::selectable_text::SelectableText::plain(SharedString::from(format!("{group}-l{n}")), if l.is_empty() { " ".to_string() } else { l.to_string() }))
                    })))
                    .child(
                        div()
                            .absolute()
                            .top(px(4.))
                            .right(px(4.))
                            .rounded(px(5.))
                            .bg(theme::rgb(theme::HOVER))
                            .when(!copied, |d| d.opacity(0.).group_hover(group, |s| s.opacity(1.)))
                            .child(copy),
                    )
                    .into_any_element(),
            );
            continue;
        }
        // Table: header row, |---| row, body rows.
        if s.starts_with('|') && lines.get(i + 1).is_some_and(|l| is_table_rule(l)) {
            flush(&mut para, &mut out, next_id());
            let mut rows = vec![cells(s)];
            i += 2;
            while i < lines.len() && lines[i].trim_start().starts_with('|') {
                rows.push(cells(lines[i].trim()));
                i += 1;
            }
            let cols = rows.iter().map(Vec::len).max().unwrap_or(1);
            let mut table = div().w_full().min_w_0().flex().flex_col().rounded(px(6.)).border_1().border_color(theme::rgb(theme::BORDER)).text_size(px(12.5)).line_height(px(18.));
            for (r, row) in rows.iter().enumerate() {
                let mut tr = div().flex().w_full().when(r > 0, |d| d.border_t_1().border_color(theme::rgb(theme::BORDER))).when(r == 0, |d| d.bg(theme::rgb(theme::HOVER)).font_weight(FontWeight::SEMIBOLD));
                for c in 0..cols {
                    let cell = row.get(c).map(String::as_str).unwrap_or("");
                    tr = tr.child(div().flex_1().min_w_0().px(px(8.)).py(px(5.)).text_color(theme::rgb(theme::TEXT)).child(inline(cell, links, next_id(), on_open)));
                }
                table = table.child(tr);
            }
            out.push(table.into_any_element());
            continue;
        }
        i += 1;
        if s.is_empty() {
            flush(&mut para, &mut out, next_id());
            continue;
        }
        if s.chars().all(|c| c == '-' || c == '*' || c == '_') && s.len() >= 3 {
            flush(&mut para, &mut out, next_id());
            out.push(div().w_full().h(px(1.)).bg(theme::rgb(theme::BORDER)).into_any_element());
            continue;
        }
        let heading = [("#### ", 13.5), ("### ", 14.5), ("## ", 16.), ("# ", 18.)].iter().find_map(|(p, size)| s.strip_prefix(p).map(|h| (h, *size)));
        if let Some((h, size)) = heading {
            flush(&mut para, &mut out, next_id());
            out.push(div().w_full().min_w_0().pt(px(6.)).text_size(px(size)).font_weight(FontWeight::SEMIBOLD).text_color(theme::rgb(theme::TEXT)).child(inline(h, links, next_id(), on_open)).into_any_element());
            continue;
        }
        if let Some(q) = s.strip_prefix("> ").or_else(|| (s == ">").then_some("")) {
            flush(&mut para, &mut out, next_id());
            out.push(
                div()
                    .w_full()
                    .min_w_0()
                    .pl(px(10.))
                    .border_l_2()
                    .border_color(theme::rgb(theme::BORDER))
                    .text_size(px(13.))
                    .line_height(px(20.))
                    .text_color(theme::rgb(theme::TEXT_MUTED))
                    .child(inline(q, links, next_id(), on_open))
                    .into_any_element(),
            );
            continue;
        }
        let bullet = s.strip_prefix("- ").or_else(|| s.strip_prefix("* ")).map(|b| ("•".to_string(), b)).or_else(|| {
            let (num, rest) = s.split_once(". ")?;
            (!num.is_empty() && num.chars().all(|c| c.is_ascii_digit())).then(|| (format!("{num}."), rest))
        });
        if let Some((mark, b)) = bullet {
            flush(&mut para, &mut out, next_id());
            let indent = (t.len() - s.len()) as f32;
            out.push(
                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .gap(px(8.))
                    .pl(px(4. + indent * 6.))
                    .text_size(px(13.5))
                    .line_height(px(21.))
                    .text_color(theme::rgb(theme::TEXT))
                    .child(div().flex_none().min_w(px(14.)).text_color(theme::rgb(theme::TEXT_FAINT)).child(mark))
                    .child(div().flex_1().min_w_0().child(inline(b, links, next_id(), on_open)))
                    .into_any_element(),
            );
            continue;
        }
        para.push(s);
    }
    flush(&mut para, &mut out, next_id());
    out
}

fn is_table_rule(l: &str) -> bool {
    let s = l.trim();
    s.starts_with('|') && s.contains('-') && s.chars().all(|c| matches!(c, '|' | '-' | ':' | ' '))
}

fn cells(row: &str) -> Vec<String> {
    let s = row.trim().trim_start_matches('|').trim_end_matches('|');
    s.split('|').map(|c| c.trim().to_string()).collect()
}

/// Plain text, its styled ranges and its clickable ranges.
#[derive(Debug, Default, PartialEq)]
pub struct Inline {
    pub text: String,
    pub styles: Vec<(Range<usize>, Style)>,
    pub links: Vec<(Range<usize>, Target)>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Style {
    Code,
    Bold,
    Link,
}

/// `code`, **bold**, [text](target) and bare words naming a file.
pub fn parse_inline(text: &str, links: &Links) -> Inline {
    let mut out = Inline::default();
    let mut rest = text;
    while !rest.is_empty() {
        let next = [rest.find('`').map(|i| (i, 0)), rest.find("**").map(|i| (i, 1)), rest.find('[').map(|i| (i, 2))].into_iter().flatten().min_by_key(|x| x.0);
        let Some((ix, kind)) = next else {
            plain(&mut out, rest, links);
            break;
        };
        match kind {
            0 | 1 => {
                let delim = if kind == 0 { "`" } else { "**" };
                let after = &rest[ix + delim.len()..];
                let Some(end) = after.find(delim) else {
                    plain(&mut out, rest, links);
                    break;
                };
                plain(&mut out, &rest[..ix], links);
                let start = out.text.len();
                let inner = &after[..end];
                out.text.push_str(inner);
                let range = start..out.text.len();
                if kind == 0 {
                    match links.resolve(inner) {
                        Some(t) => {
                            out.styles.push((range.clone(), Style::Link));
                            out.links.push((range, t));
                        }
                        None => out.styles.push((range, Style::Code)),
                    }
                } else {
                    out.styles.push((range, Style::Bold));
                }
                rest = &after[end + delim.len()..];
            }
            _ => {
                // [label](target)
                let after = &rest[ix + 1..];
                let parsed = after.find("](").and_then(|close| {
                    let tail = &after[close + 2..];
                    tail.find(')').map(|end| (&after[..close], &tail[..end], close + 2 + end + 1))
                });
                let Some((label, target, used)) = parsed else {
                    plain(&mut out, &rest[..ix + 1], links);
                    rest = after;
                    continue;
                };
                plain(&mut out, &rest[..ix], links);
                let start = out.text.len();
                out.text.push_str(label);
                let range = start..out.text.len();
                match links.resolve(target) {
                    Some(t) => {
                        out.styles.push((range.clone(), Style::Link));
                        out.links.push((range, t));
                    }
                    None => out.styles.push((range, Style::Code)),
                }
                rest = &after[used..];
            }
        }
    }
    out
}

/// Plain text, linking words that name an existing file (`docs/plan.md`, `src\main.rs:12`).
fn plain(out: &mut Inline, text: &str, links: &Links) {
    let base = out.text.len();
    out.text.push_str(text);
    let mut pos = 0;
    for word in text.split(char::is_whitespace) {
        let start = pos;
        pos += word.len() + 1;
        let w = word.trim_matches(|c: char| matches!(c, ',' | ';' | '(' | ')' | '"' | '\'' | '¿' | '?' | '!'));
        let w = w.strip_suffix('.').unwrap_or(w);
        let w = w.strip_suffix(':').unwrap_or(w);
        let looks_like_file = w.rsplit_once('.').is_some_and(|(stem, ext)| !stem.is_empty() && (1..=5).contains(&ext.len()) && ext.chars().all(|c| c.is_ascii_alphanumeric()) && ext.chars().any(|c| c.is_ascii_alphabetic()));
        if w.len() < 3 || !looks_like_file {
            continue;
        }
        if let Some(t @ Target::File(_)) = links.resolve(w) {
            let off = word.find(w).unwrap_or(0);
            let r = base + start + off..base + start + off + w.len();
            out.styles.push((r.clone(), Style::Link));
            out.links.push((r, t));
        }
    }
}

fn inline(text: &str, links: &Links, id: SharedString, on_open: &OnOpen) -> gpui::AnyElement {
    let parsed = parse_inline(text, links);
    let mut styles = parsed.styles.clone();
    styles.sort_by_key(|s| s.0.start);
    let highlights: Vec<(Range<usize>, HighlightStyle)> = styles
        .into_iter()
        .map(|(r, s)| {
            let h = match s {
                Style::Code => HighlightStyle { color: Some(theme::rgb(theme::MODIFIED)), ..Default::default() },
                Style::Bold => HighlightStyle { font_weight: Some(FontWeight::SEMIBOLD), ..Default::default() },
                Style::Link => HighlightStyle {
                    color: Some(theme::rgb(theme::INFO)),
                    underline: Some(gpui::UnderlineStyle { thickness: px(1.), color: Some(theme::rgb(theme::INFO)), wavy: false }),
                    ..Default::default()
                },
            };
            (r, h)
        })
        .collect();
    let text = crate::selectable_text::SelectableText::new(id, SharedString::from(parsed.text), |t| StyledText::new(t).with_highlights(highlights));
    if parsed.links.is_empty() {
        return text.into_any_element();
    }
    let (ranges, targets): (Vec<_>, Vec<_>) = parsed.links.into_iter().unzip();
    let on_open = on_open.clone();
    text
        .on_click(ranges, move |ix, window, cx| {
            if let Some(t) = targets.get(ix) {
                on_open(t.clone(), window, cx);
            }
        })
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inline_links_code_and_files() {
        let dir = std::env::temp_dir().join(format!("jt-md-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("docs")).unwrap();
        std::fs::write(dir.join("docs/plan.md"), "x").unwrap();
        let links = Links::new(Some(dir.clone()));
        let p = parse_inline("Lee [el plan](docs/plan.md) y `docs/plan.md:3`, no `cargo test`; ver docs/plan.md. **ok** https://x.io", &links);
        assert_eq!(p.text, "Lee el plan y docs/plan.md:3, no cargo test; ver docs/plan.md. ok https://x.io");
        let file = Target::File(dir.join("docs/plan.md"));
        let linked: Vec<(&str, &Target)> = p.links.iter().map(|(r, t)| (&p.text[r.clone()], t)).collect();
        assert_eq!(linked, vec![("el plan", &file), ("docs/plan.md:3", &file), ("docs/plan.md", &file)]);
        assert!(p.styles.iter().any(|(r, s)| *s == Style::Code && &p.text[r.clone()] == "cargo test"));
        assert!(p.styles.iter().any(|(r, s)| *s == Style::Bold && &p.text[r.clone()] == "ok"));
        // Remote chats: no file links, but URLs still work.
        let remote = Links::new(None);
        assert!(parse_inline("`docs/plan.md`", &remote).links.is_empty());
        assert_eq!(parse_inline("[web](https://x.io)", &remote).links, vec![(0..3, Target::Url("https://x.io".into()))]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn tables_are_detected() {
        assert!(is_table_rule("|---|:--:|"));
        assert!(!is_table_rule("| a | b |"));
        assert_eq!(cells("| a | **b** |"), vec!["a", "**b**"]);
    }
}
