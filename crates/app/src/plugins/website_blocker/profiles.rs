//! Custom block profiles, made from the plugin page: a name, a list of sites, where they are
//! blocked (whole system, Brave, or Brave without videos) and, for Brave, optional allowed
//! hours. Stored in `<state>/block-profiles.json` (owned by the app; settings.toml stays the
//! user's hand-edited file).
//!
//! Switching a profile off takes 24 h, like the plugin's other parts; it can only be deleted
//! once it's off.

use serde::{Deserialize, Serialize};
use workspace_state::{ScheduleWindow, Settings, WebsiteSchedule};

use super::website_block::UNBLOCK_DELAY_SECS;

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    /// /etc/hosts: every app and browser.
    System,
    /// Blanked in Brave.
    #[default]
    Brave,
    /// Brave hides and stops their videos.
    NoVideo,
}

impl Mode {
    pub const ALL: [Mode; 3] = [Mode::System, Mode::Brave, Mode::NoVideo];

    pub fn label(self) -> &'static str {
        match self {
            Mode::System => "Todo el sistema",
            Mode::Brave => "Brave",
            Mode::NoVideo => "Brave sin videos",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Profile {
    pub id: u64,
    pub name: String,
    pub websites: Vec<String>,
    pub mode: Mode,
    /// Hours the sites are reachable (Brave mode only). Empty = always blocked.
    pub allowed: Vec<ScheduleWindow>,
    pub enabled: bool,
    /// When it was switched off (it keeps blocking for 24 h).
    pub off_since: Option<i64>,
}

impl Profile {
    /// Still blocking: on, or switched off less than 24 h ago.
    pub fn active(&self, now: i64) -> bool {
        self.enabled || self.off_since.is_some_and(|t| now - t < UNBLOCK_DELAY_SECS)
    }

    /// When a pending "off" takes effect.
    pub fn off_at(&self, now: i64) -> Option<i64> {
        (!self.enabled).then_some(self.off_since?).map(|t| t + UNBLOCK_DELAY_SECS).filter(|t| *t > now)
    }
}

fn path() -> std::path::PathBuf {
    workspace_state::state_dir().join("block-profiles.json")
}

pub fn load() -> Vec<Profile> {
    std::fs::read_to_string(path()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

pub fn save(list: &[Profile]) -> std::io::Result<()> {
    let p = path();
    if let Some(dir) = p.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = p.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_string_pretty(list).unwrap_or_default())?;
    std::fs::rename(&tmp, &p)
}

pub fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// Add the active profiles to `s` (`brave`: whether the plugin's Brave part is on;
/// `system`: whether its /etc/hosts part is on).
pub fn apply(s: &mut Settings, list: &[Profile], now: i64, system: bool, brave: bool) {
    for p in list.iter().filter(|p| p.active(now)) {
        match p.mode {
            Mode::System if system => s.blocked_websites.extend(p.websites.iter().cloned()),
            Mode::Brave if brave && p.allowed.is_empty() => s.brave_blocked_websites.extend(p.websites.iter().cloned()),
            Mode::Brave if brave => s.website_schedules.push(WebsiteSchedule { name: p.name.clone(), websites: p.websites.clone(), allowed: p.allowed.clone(), utc_offset: None }),
            Mode::NoVideo if brave => s.brave_no_video_websites.extend(p.websites.iter().cloned()),
            _ => {}
        }
    }
}

/// Sites typed by the user: separated by commas, spaces or new lines.
pub fn parse_sites(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for s in text.split([',', ' ', '\n', ';']).map(super::categories::bare) {
        if s.contains('.') && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.') && !out.contains(&s) {
            out.push(s);
        }
    }
    out
}

const DAYS_EN: [&str; 7] = ["sun", "mon", "tue", "wed", "thu", "fri", "sat"];
const DAYS_ES: [&str; 7] = ["dom", "lun", "mar", "mie", "jue", "vie", "sab"];

fn day(s: &str) -> Option<usize> {
    let s: String = s.trim().to_lowercase().replace('é', "e").replace('á', "a").chars().take(3).collect();
    DAYS_ES.iter().position(|d| *d == s).or_else(|| DAYS_EN.iter().position(|d| *d == s))
}

fn hm(s: &str) -> Option<String> {
    let (h, m) = s.trim().split_once(':').unwrap_or((s.trim(), "0"));
    let (h, m): (u32, u32) = (h.parse().ok()?, m.parse().ok()?);
    (h <= 24 && m < 60).then(|| format!("{:02}:{m:02}", h % 24))
}

/// Allowed hours as typed: windows separated by ";", each "<days> [HH:MM-HH:MM]".
/// Days: "lun-vie", "sab,dom", "todos"; no hours = the whole day.
/// E.g. "dom" (Sundays) or "lun-vie 18:00-20:00; sab,dom".
pub fn parse_schedule(text: &str) -> Result<Vec<ScheduleWindow>, String> {
    let mut out = Vec::new();
    for part in text.split(';').map(str::trim).filter(|p| !p.is_empty()) {
        let is_hours = |h: &str| h.starts_with(|c: char| c.is_ascii_digit());
        let (days_txt, hours) = match part.rsplit_once(' ') {
            Some((d, h)) if is_hours(h) => (d.trim(), Some(h)),
            _ if is_hours(part) => ("", Some(part)),
            _ => (part, None),
        };
        let mut days = Vec::new();
        let lower = days_txt.to_lowercase();
        if !(lower.is_empty() || lower.starts_with("todo")) {
            for tok in lower.split(',').map(str::trim).filter(|t| !t.is_empty()) {
                let bad = || format!("día no válido: “{tok}” (usa lun, mar, mié, jue, vie, sáb, dom)");
                if let Some((a, b)) = tok.split_once('-') {
                    let (a, b) = (day(a).ok_or_else(bad)?, day(b).ok_or_else(bad)?);
                    let mut i = a;
                    loop {
                        days.push(DAYS_EN[i].to_string());
                        if i == b {
                            break;
                        }
                        i = (i + 1) % 7;
                    }
                } else {
                    days.push(DAYS_EN[day(tok).ok_or_else(bad)?].to_string());
                }
            }
        }
        let (start, end) = match hours {
            None => ("00:00".to_string(), "00:00".to_string()),
            Some(h) => {
                let bad = || format!("hora no válida: “{h}” (usa 18:00-20:00)");
                let (a, b) = h.split_once('-').ok_or_else(bad)?;
                (hm(a).ok_or_else(bad)?, hm(b).ok_or_else(bad)?)
            }
        };
        out.push(ScheduleWindow { days, start, end });
    }
    Ok(out)
}

/// Inverse of `parse_schedule` (Spanish day names).
pub fn describe_schedule(list: &[ScheduleWindow]) -> String {
    list.iter()
        .map(|w| {
            let days = w.days.iter().filter_map(|d| DAYS_EN.iter().position(|x| x == d)).map(|i| DAYS_ES[i]).collect::<Vec<_>>().join(",");
            let days = if days.is_empty() { "todos".to_string() } else { days };
            if w.start == w.end { days } else { format!("{days} {}-{}", w.start, w.end) }
        })
        .collect::<Vec<_>>()
        .join("; ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(days: &[&str], start: &str, end: &str) -> ScheduleWindow {
        ScheduleWindow { days: days.iter().map(|d| d.to_string()).collect(), start: start.into(), end: end.into() }
    }

    #[test]
    fn schedules_round_trip() {
        assert_eq!(parse_schedule("dom").unwrap(), vec![w(&["sun"], "00:00", "00:00")]);
        assert_eq!(parse_schedule("lun-vie 18:00-20:00; sáb,dom").unwrap(), vec![w(&["mon", "tue", "wed", "thu", "fri"], "18:00", "20:00"), w(&["sat", "sun"], "00:00", "00:00")]);
        assert_eq!(parse_schedule("todos 7-9").unwrap(), vec![w(&[], "07:00", "09:00")]);
        assert_eq!(parse_schedule("").unwrap(), vec![]);
        assert!(parse_schedule("xyz").is_err() && parse_schedule("lun 25:00-1").is_err());
        let txt = "lun,mar 18:00-20:00; dom";
        assert_eq!(describe_schedule(&parse_schedule(txt).unwrap()), txt);
    }

    #[test]
    fn sites_and_activity() {
        assert_eq!(parse_sites("https://www.Netflix.com/x, primevideo.com\nnodot  netflix.com"), vec!["netflix.com", "primevideo.com"]);
        let mut p = Profile { enabled: false, off_since: Some(1000), websites: vec!["a.com".into()], ..Default::default() };
        assert!(p.active(1000 + UNBLOCK_DELAY_SECS - 1) && !p.active(1000 + UNBLOCK_DELAY_SECS));
        let mut s = Settings::default();
        apply(&mut s, &[p.clone()], 1000, true, true);
        assert_eq!(s.brave_blocked_websites, vec!["a.com"]);
        p.mode = Mode::System;
        let mut s = Settings::default();
        apply(&mut s, &[p], 1000, false, true);
        assert!(s.blocked_websites.is_empty());
    }
}
