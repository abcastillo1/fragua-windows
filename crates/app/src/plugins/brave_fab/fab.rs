//! Floating "Ask Claude" button inside Brave. While Brave is the front app, the active tab gets
//! a small draggable button (JS injected through AppleScript, like the element picker; no
//! extension). It opens a box to write a prompt and pick the project; Fragua then opens a new
//! Claude Code terminal with it.
//!
//! The page and the app talk through `window.__jtOut`: the page queues messages, a background
//! thread drains them about once a second (works on any page, whatever its CSP).
//!
//! On/off is the "brave-fab" plugin (checked on every poll, so toggling applies live).
//! Settings: `<state dir>/brave-fab.json`
//! `{"model": "sonnet", "rules": [{"d": "bemovil.net", "p": "bemovil"}], "pos": {"x": 1200, "y": 700}}`
//! A rule sends pages of that domain (and its subdomains) to that project id by default.
//! `model` (sonnet, opus or haiku) is the one preselected in the box; the last one picked there
//! is saved here.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use futures::StreamExt;
use gpui::App;
use serde::{Deserialize, Serialize};
use serde_json::Value;

const FAB_JS: &str = include_str!("../../../assets/brave_fab.js");
const TARGET: &str = "active tab of front window";
/// How long after turning the plugin off (or launching with it off) open tabs get cleaned up.
const CLEANUP: Duration = Duration::from_secs(10 * 60);

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
struct Rule {
    /// Domain; matches itself and its subdomains.
    d: String,
    /// Project id.
    p: String,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
struct Pos {
    x: i64,
    y: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
struct Config {
    model: String,
    rules: Vec<Rule>,
    pos: Option<Pos>,
}

const MODELS: [&str; 3] = ["sonnet", "opus", "haiku"];

fn valid_model(m: &str) -> Option<String> {
    MODELS.contains(&m).then(|| m.to_string())
}

impl Default for Config {
    fn default() -> Self {
        let rule = |d: &str, p: &str| Rule { d: d.into(), p: p.into() };
        Config { model: "sonnet".into(), rules: vec![rule("bemovil.net", "bemovil"), rule("talkia.co", "employees"), rule("blokay.com", "blokay")], pos: None }
    }
}

fn config_path() -> PathBuf {
    workspace_state::state_dir().join("brave-fab.json")
}

fn load_config() -> Config {
    match std::fs::read(config_path()) {
        Ok(b) => serde_json::from_slice(&b).unwrap_or_default(),
        Err(_) => {
            // First run: write the defaults so the rules can be edited.
            let cfg = Config::default();
            save_config(&cfg);
            cfg
        }
    }
}

fn save_config(cfg: &Config) {
    let path = config_path();
    if let Ok(json) = serde_json::to_vec_pretty(cfg) {
        let tmp = path.with_extension("json.tmp");
        if std::fs::write(&tmp, json).is_ok() {
            let _ = std::fs::rename(tmp, path);
        }
    }
}

/// A prompt written in the page, ready to open in a Claude terminal.
struct Job {
    project: Option<String>,
    prompt_file: PathBuf,
    model: String,
}

pub fn init(cx: &mut App) {
    let (tx, mut rx) = futures::channel::mpsc::unbounded::<Job>();
    std::thread::spawn(move || run(tx));
    cx.spawn(async move |cx| {
        while let Some(job) = rx.next().await {
            if cx.update(|cx| dispatch(job, cx)).is_err() {
                break;
            }
        }
    })
    .detach();
}

/// Open the prompt in the window that has its project (else the front window).
fn dispatch(job: Job, cx: &mut App) {
    use crate::workspace::{Workspace, workspace_windows};
    let wins = workspace_windows(cx);
    let target = job
        .project
        .as_deref()
        .and_then(|id| wins.iter().find(|w| w.read(cx).is_ok_and(|ws| ws.active_project_id() == Some(id))).copied())
        .or_else(|| cx.active_window().and_then(|w| w.downcast::<Workspace>()))
        .or_else(|| wins.first().copied());
    let Some(target) = target else { return };
    let _ = target.update(cx, |ws, window, cx| {
        ws.open_brave_prompt(job.project, job.prompt_file, job.model, window, cx);
        window.activate_window();
    });
    cx.activate(true);
}

fn run(tx: futures::channel::mpsc::UnboundedSender<Job>) {
    let mut cfg = load_config();
    let mut projects = project_list();
    let mut loaded = Instant::now();
    // While off, keep removing the button from tabs that still have it (they had it injected
    // before), for a while after turning off or launching; then stop touching Brave.
    let mut was_on = true;
    let mut cleanup_until = Instant::now() + CLEANUP;
    loop {
        std::thread::sleep(Duration::from_millis(800));
        let on = crate::plugins::enabled(crate::plugins::BRAVE_FAB);
        if was_on && !on {
            cleanup_until = Instant::now() + CLEANUP;
        }
        was_on = on;
        if !on {
            if Instant::now() < cleanup_until && brave_frontmost() {
                let _ = crate::brave::js_in(TARGET, "(function(){if(window.__jtFabDestroy){window.__jtFabDestroy();window.__jtFabDestroy=null;}return '';})()");
            }
            continue;
        }
        if !brave_frontmost() {
            continue;
        }
        if loaded.elapsed() > Duration::from_secs(10) {
            let (pos, model) = (cfg.pos, cfg.model.clone());
            cfg = load_config();
            // Changed in the page since the file was read: keep the newest.
            cfg.pos = pos.or(cfg.pos);
            cfg.model = valid_model(&model).unwrap_or(cfg.model);
            projects = project_list();
            loaded = Instant::now();
        }
        let ver = version(&cfg, &projects);
        let drain = format!("(function(){{if(window.__jtFabVer!=='{ver}')return '#inject';var o=window.__jtOut||[];window.__jtOut=[];return o.length?JSON.stringify(o):'';}})()");
        // Errors: no window, a page JavaScript can't run on (brave://, new tab), or Brave
        // blocking JavaScript from Apple Events. Nothing to do but try again later.
        let Ok(out) = crate::brave::js_in(TARGET, &drain) else { continue };
        if out.trim() == "#inject" {
            let cfg_json = serde_json::json!({
                "ver": ver,
                "model": cfg.model,
                "projects": projects.iter().map(|(id, name)| serde_json::json!({"id": id, "name": name})).collect::<Vec<_>>(),
                "rules": cfg.rules,
                "pos": cfg.pos,
            });
            let _ = crate::brave::js_in(TARGET, &FAB_JS.replace("__CFG__", &cfg_json.to_string()));
            continue;
        }
        let Ok(Value::Array(messages)) = serde_json::from_str::<Value>(out.trim()) else { continue };
        for m in messages {
            match m.get("t").and_then(|t| t.as_str()) {
                Some("pos") => {
                    let n = |k: &str| m.get(k).and_then(|v| v.as_i64());
                    if let (Some(x), Some(y)) = (n("x"), n("y")) {
                        cfg.pos = Some(Pos { x, y });
                        save_config(&cfg);
                    }
                }
                Some("model") => {
                    if let Some(model) = m.get("model").and_then(|v| v.as_str()).and_then(valid_model) {
                        cfg.model = model;
                        save_config(&cfg);
                    }
                }
                Some("send") => {
                    if let Some(job) = make_job(&m, &cfg.model) {
                        let _ = tx.unbounded_send(job);
                    }
                }
                _ => {}
            }
        }
    }
}

/// Projects offered in the box (id, name), in the order of the sidebar.
fn project_list() -> Vec<(String, String)> {
    workspace_state::StateStore::default_location().load().projects.into_iter().map(|p| (p.id, p.name)).collect()
}

/// Changes when the projects, the rules or the script itself do (a change re-injects the
/// button, so pages already open pick up a new version of the app).
fn version(cfg: &Config, projects: &[(String, String)]) -> String {
    let text = format!("{:?}{:?}{FAB_JS}", cfg.rules, projects);
    let h = text.bytes().fold(5381u64, |h, b| h.wrapping_mul(33) ^ b as u64);
    format!("{h:x}")
}

fn make_job(m: &Value, default_model: &str) -> Option<Job> {
    let s = |k: &str| m.get(k).and_then(|v| v.as_str()).unwrap_or_default().trim().to_string();
    let text = s("text");
    if text.is_empty() {
        return None;
    }
    let mut p = format!("{text}\n\n---\nEnviado desde Brave con el botón flotante de Fragua.\n");
    let (url, title, sel) = (s("url"), s("title"), s("sel"));
    if !url.is_empty() {
        p.push_str(&format!("- Página: {title} — {url}\n"));
    }
    if !sel.is_empty() {
        p.push_str(&format!("- Texto seleccionado en la página:\n```\n{sel}\n```\n"));
    }
    p.push_str("Si necesitas ver la pestaña, usa brave_tabs, brave_eval_js o brave_screenshot.\n");

    let dir = workspace_state::state_dir().join("brave-ask");
    std::fs::create_dir_all(&dir).ok()?;
    // Keep only the latest few prompt files.
    if let Ok(rd) = std::fs::read_dir(&dir) {
        let mut files: Vec<_> = rd.flatten().filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path()))).collect();
        files.sort();
        for (_, f) in files.iter().rev().skip(10) {
            let _ = std::fs::remove_file(f);
        }
    }
    let ts = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
    let prompt_file = dir.join(format!("{ts}.md"));
    std::fs::write(&prompt_file, p).ok()?;
    let project = Some(s("project")).filter(|p| !p.is_empty());
    let model = valid_model(&s("model")).unwrap_or_else(|| default_model.to_string());
    Some(Job { project, prompt_file, model })
}

/// Is Brave the app in front? (The button only matters, and AppleScript only runs, then.)
#[allow(unexpected_cfgs)] // objc 0.2 macros
fn brave_frontmost() -> bool {
    use objc::runtime::Object;
    use objc::{class, msg_send, sel, sel_impl};
    objc::rc::autoreleasepool(|| unsafe {
        let ws: *mut Object = msg_send![class!(NSWorkspace), sharedWorkspace];
        if ws.is_null() {
            return false;
        }
        let app: *mut Object = msg_send![ws, frontmostApplication];
        if app.is_null() {
            return false;
        }
        let id: *mut Object = msg_send![app, bundleIdentifier];
        if id.is_null() {
            return false;
        }
        let c: *const std::os::raw::c_char = msg_send![id, UTF8String];
        !c.is_null() && std::ffi::CStr::from_ptr(c).to_string_lossy().starts_with("com.brave.Browser")
    })
}
