//! Visited pages for the address-bar suggestions (`<state>/browser/history.json`, newest
//! 5 000 kept). In memory for the session; written in the background after each visit.

use std::sync::Mutex;

use serde::{Deserialize, Serialize};

const MAX: usize = 5000;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Visit {
    pub url: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub visits: u32,
    /// Unix time of the last visit.
    #[serde(default)]
    pub last: i64,
}

static HISTORY: Mutex<Option<Vec<Visit>>> = Mutex::new(None);
static WRITING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn file() -> std::path::PathBuf {
    super::data_dir().join("history.json")
}

fn with<R>(f: impl FnOnce(&mut Vec<Visit>) -> R) -> R {
    let mut g = HISTORY.lock().unwrap_or_else(|e| e.into_inner());
    let list = g.get_or_insert_with(|| std::fs::read_to_string(file()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default());
    f(list)
}

fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// Pages worth remembering (not blank pages, searches' result pages are fine).
fn keep(url: &str) -> bool {
    (url.starts_with("http://") || url.starts_with("https://")) && url.len() < 2048
}

/// A page finished loading (or its title changed).
pub fn record(url: &str, title: &str) {
    if !keep(url) {
        return;
    }
    let changed = with(|list| {
        if let Some(v) = list.iter_mut().find(|v| v.url == url) {
            let fresh = now() - v.last > 30;
            if fresh {
                v.visits += 1;
                v.last = now();
            }
            if !title.is_empty() && v.title != title {
                v.title = title.to_string();
                return true;
            }
            fresh
        } else {
            list.push(Visit { url: url.to_string(), title: title.to_string(), visits: 1, last: now() });
            if list.len() > MAX {
                list.sort_by_key(|v| std::cmp::Reverse(v.last));
                list.truncate(MAX);
            }
            true
        }
    });
    if changed {
        save_soon();
    }
}

/// Writes the list from a background thread, at most one write in flight.
fn save_soon() {
    if WRITING.swap(true, std::sync::atomic::Ordering::SeqCst) {
        return;
    }
    std::thread::spawn(|| {
        std::thread::sleep(std::time::Duration::from_secs(2));
        WRITING.store(false, std::sync::atomic::Ordering::SeqCst);
        let json = with(|list| serde_json::to_string(list).unwrap_or_default());
        let path = file();
        let _ = std::fs::create_dir_all(path.parent().unwrap_or(&path));
        let tmp = path.with_extension("json.tmp");
        if std::fs::write(&tmp, json).is_ok() {
            let _ = std::fs::rename(tmp, path);
        }
    });
}

/// Merges visits imported from another browser (counts and dates keep the highest). Returns
/// how many pages were new.
pub fn import(visits: Vec<Visit>) -> usize {
    let added = with(|list| {
        let mut ix: std::collections::HashMap<String, usize> = list.iter().enumerate().map(|(i, v)| (v.url.clone(), i)).collect();
        let mut added = 0;
        for v in visits.into_iter().filter(|v| keep(&v.url)) {
            match ix.get(&v.url) {
                Some(&i) => {
                    let e = &mut list[i];
                    e.visits = e.visits.max(v.visits);
                    e.last = e.last.max(v.last);
                    if e.title.is_empty() {
                        e.title = v.title;
                    }
                }
                None => {
                    ix.insert(v.url.clone(), list.len());
                    list.push(v);
                    added += 1;
                }
            }
        }
        if list.len() > MAX {
            list.sort_by_key(|v| std::cmp::Reverse(v.last));
            list.truncate(MAX);
        }
        added
    });
    save_soon();
    added
}

/// Up to `n` past pages matching every word of `query` (URL or title), best first: pages whose
/// host starts with the query, then by visits and recency.
pub fn suggest(query: &str, n: usize) -> Vec<Visit> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return Vec::new();
    }
    let words: Vec<&str> = q.split_whitespace().collect();
    let t = now();
    with(|list| {
        let mut hits: Vec<(f64, &Visit)> = list
            .iter()
            .filter_map(|v| {
                let url = super::display_url(&v.url).to_lowercase();
                let title = v.title.to_lowercase();
                if !words.iter().all(|w| url.contains(w) || title.contains(w)) {
                    return None;
                }
                let age_days = ((t - v.last).max(0) as f64) / 86400.;
                let mut score = f64::from(v.visits).ln_1p() * 2. - age_days.ln_1p();
                if url.starts_with(&q) {
                    score += 6.;
                    // The bare site beats its deep pages.
                    score -= url.matches('/').count() as f64;
                }
                Some((score, v))
            })
            .collect();
        hits.sort_by(|a, b| b.0.total_cmp(&a.0));
        hits.into_iter().take(n).map(|(_, v)| v.clone()).collect()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn suggests_by_prefix_then_visits() {
        with(|l| {
            l.clear();
            l.push(Visit { url: "https://news.ycombinator.com/item?id=1".into(), title: "Show HN: GitHub thing".into(), visits: 9, last: now() });
            l.push(Visit { url: "https://github.com/".into(), title: "GitHub".into(), visits: 2, last: now() });
            l.push(Visit { url: "https://github.com/judare/fragua/pulls".into(), title: "Pull requests".into(), visits: 3, last: now() });
        });
        let s = suggest("github", 5);
        assert_eq!(s.len(), 3);
        assert_eq!(s[0].url, "https://github.com/");
        assert_eq!(suggest("pull fragua", 5).len(), 1);
        assert!(suggest("  ", 5).is_empty());
    }
}
