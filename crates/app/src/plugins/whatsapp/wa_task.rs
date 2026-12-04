//! "Tarea para Claude" in a WhatsApp chat: the user marks the first and last message of what a
//! client asked for and picks the project; everything in between (text, pictures, videos,
//! documents, voice notes with their transcription) becomes a task folder with a `TAREA.md`,
//! and a Claude Code session opens in the project to work on it (DECISIONS.md D22).
//!
//! In a remote project the folder is uploaded to the server (`~/.fragua/tareas/…`), where its
//! Claude session runs. [`gather`] and [`place`] are shared with the automatic tasks (`wa_auto`).

use std::path::{Path, PathBuf};

use chrono::{Local, TimeZone};
use whatsapp::{ChatMessage, MsgKind, WhatsApp, task};

use crate::wa_reply::AskPlan;

/// Bigger media isn't uploaded to a server (base64 over the shell connection); the task says
/// where it is on this computer instead.
const MAX_UPLOAD: u64 = 20 * 1024 * 1024;
/// Task folders kept locally.
const KEEP: usize = 20;

fn when(ts: i64) -> String {
    Local.timestamp_opt(ts, 0).single().map(|t| t.format("%Y-%m-%d %H:%M").to_string()).unwrap_or_default()
}

/// The chat's messages from `a` to `b` (both included, any order).
pub fn messages(wa: &WhatsApp, jid: &str, a: &str, b: &str) -> Result<Vec<ChatMessage>, String> {
    let store = wa.store();
    let ma = store.message(jid, a).ok_or("No encontré el mensaje de inicio.")?;
    let mb = store.message(jid, b).ok_or("No encontré el mensaje final.")?;
    let all = store.messages_from(jid, ma.ts.min(mb.ts));
    task::range(&all, a, b).ok_or_else(|| "No pude armar el rango de mensajes.".into())
}

/// A task's messages gathered into a local folder.
pub struct Gathered {
    /// Local folder (holds `archivos/` and, once written, `TAREA.md`).
    pub dir: PathBuf,
    /// Folder name, also used on the server.
    pub name: String,
    pub chat_name: String,
    /// One Markdown line per message.
    pub lines: Vec<String>,
    /// (local file, name in `archivos/`).
    pub copied: Vec<(PathBuf, String)>,
    /// Media that couldn't be downloaded.
    pub missing: usize,
    pub counts: (usize, usize, usize, usize),
}

/// Blocking: downloads the media of messages `a..=b` into `dir/archivos/`, transcribing voice
/// notes (waiting for whisper's first-run setup if needed).
pub fn gather(wa: &WhatsApp, jid: &str, a: &str, b: &str, dir: &Path) -> Result<Gathered, String> {
    let store = wa.store();
    let mut msgs = messages(wa, jid, a, b)?;
    let files_dir = dir.join("archivos");
    std::fs::create_dir_all(&files_dir).map_err(|e| e.to_string())?;
    if msgs.iter().any(|m| matches!(m.kind, MsgKind::Voice | MsgKind::Audio)) && !whatsapp::transcribe::available() {
        let _ = whatsapp::transcribe::ensure();
    }
    let work = whatsapp::data_dir().join("tmp");
    let (mut lines, mut copied, mut missing) = (Vec::new(), Vec::new(), 0);
    for (i, m) in msgs.iter_mut().enumerate() {
        let mut file = None;
        if m.kind.has_media() {
            let media = match m.media.clone().filter(|p| p.is_file()) {
                Some(p) => Ok(p),
                None => wa.download_now(jid, &m.id),
            };
            match media {
                Ok(src) => {
                    if matches!(m.kind, MsgKind::Voice | MsgKind::Audio)
                        && m.transcript.is_none()
                        && whatsapp::transcribe::available()
                        && let Ok(t) = whatsapp::transcribe::transcribe(&src, &work)
                    {
                        store.set_transcript(jid, &m.id, &t);
                        m.transcript = Some(t);
                    }
                    let ext = src.extension().map(|e| e.to_string_lossy().to_string()).unwrap_or_default();
                    let name = task::file_name(i + 1, m, &ext);
                    if std::fs::copy(&src, files_dir.join(&name)).is_ok() {
                        file = Some(format!("archivos/{name}"));
                        copied.push((files_dir.join(&name), name));
                    } else {
                        missing += 1;
                    }
                }
                Err(_) => missing += 1,
            }
        }
        lines.push(task::line(m, file.as_deref(), &when(m.ts)));
    }
    let name = dir.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    Ok(Gathered { dir: dir.to_path_buf(), name, chat_name: store.display_name(jid), lines, copied, missing, counts: task::counts(&msgs) })
}

/// Where Claude finds the task folder.
pub struct Placed {
    /// The folder as Claude sees it: local path, or path on the server.
    pub dir: String,
    /// Files left on this computer (too big to upload).
    pub oversized: Vec<String>,
}

/// Local projects use the folder as is; remote ones get it uploaded to
/// `~/.fragua/<sub>/<name>` on the server.
pub fn place(g: &Gathered, project: &workspace_state::Project, sub: &str) -> Result<Placed, String> {
    let Some(remote) = &project.remote else {
        return Ok(Placed { dir: g.dir.display().to_string(), oversized: Vec::new() });
    };
    let conn = crate::remote_project::conn(&remote.server)?;
    let home = conn.home().map_err(|e| e.to_string())?;
    let rdir = format!("{}/.fragua/{sub}/{}", home.trim_end_matches('/'), g.name);
    conn.mkdir(&format!("{rdir}/archivos")).map_err(|e| e.to_string())?;
    let mut oversized = Vec::new();
    for (local, name) in &g.copied {
        if std::fs::metadata(local).map(|m| m.len()).unwrap_or(0) > MAX_UPLOAD {
            oversized.push(format!("archivos/{name} (en mi computadora: {})", local.display()));
            continue;
        }
        let data = std::fs::read(local).map_err(|e| e.to_string())?;
        conn.write(&format!("{rdir}/archivos/{name}"), &data).map_err(|e| format!("subiendo {name}: {e}"))?;
    }
    Ok(Placed { dir: rdir, oversized })
}

/// The task as Markdown: `instructions` first, then notes and the whole conversation.
pub fn document(g: &Gathered, placed: &Placed, instructions: &str) -> String {
    let (n, visual, voice, docs) = g.counts;
    let mut p = format!(
        "# Tarea desde WhatsApp — {}\n\n\
         Mi cliente me pidió esto por WhatsApp. Abajo está la conversación completa de la tarea ({n} mensajes: {visual} imágenes/videos, {voice} audios, {docs} documentos). \
         Los archivos están en `{}/archivos/`; las notas de voz vienen transcritas.\n\n{instructions}",
        g.chat_name, placed.dir
    );
    if g.missing > 0 {
        p.push_str(&format!("\nNota: {} archivo(s) no se pudieron descargar de WhatsApp.\n", g.missing));
    }
    if !placed.oversized.is_empty() {
        p.push_str("\nNo subí al servidor estos archivos por su tamaño:\n");
        for o in &placed.oversized {
            p.push_str(&format!("- {o}\n"));
        }
    }
    p.push_str(&format!("\n## Conversación (\"Yo\" soy yo)\n\nChat: {}\n\n", g.chat_name));
    p.push_str(&g.lines.join("\n"));
    p.push('\n');
    p
}

/// Write `TAREA.md` locally and, for a remote project, next to the uploaded files. Returns the
/// path Claude reads it from.
pub fn write_doc(g: &Gathered, placed: &Placed, project: &workspace_state::Project, doc: &str) -> Result<PathBuf, String> {
    let local = g.dir.join("TAREA.md");
    std::fs::write(&local, doc).map_err(|e| e.to_string())?;
    match &project.remote {
        Some(remote) => {
            let f = format!("{}/TAREA.md", placed.dir);
            crate::remote_project::conn(&remote.server)?.write(&f, doc.as_bytes()).map_err(|e| e.to_string())?;
            Ok(PathBuf::from(f))
        }
        None => Ok(local),
    }
}

/// Blocking: gathers, uploads for a remote project, and returns the interactive session to open.
pub fn prepare(wa: &WhatsApp, jid: &str, a: &str, b: &str, project: &workspace_state::Project) -> Result<AskPlan, String> {
    let base = workspace_state::state_dir().join("wa-tasks");
    prune(&base);
    let dir = base.join(chrono::Local::now().format("%Y%m%d-%H%M%S").to_string());
    let g = gather(wa, jid, a, b, &dir)?;
    let placed = place(&g, project, "tareas")?;
    let instructions = format!(
        "Proyecto: **{}**\n\n\
         ## Cómo trabajarla\n\
         1. Lee TODO antes de empezar: cada mensaje y cada imagen o documento (ábrelos con Read). Las capturas suelen mostrar el error o cómo debe quedar.\n\
         2. Investiga el proyecto (código, README, CLAUDE.md, docs, historial de git) para ubicar dónde va el cambio.\n\
         3. Antes de editar, dame en pocas líneas lo que entendiste que pide el cliente y tu plan. Si algo es ambiguo o falta información, pregúntame en vez de suponer.\n\
         4. Implementa siguiendo la arquitectura y el estilo que ya tiene el proyecto, y verifica (tests, build o lo que aplique).\n\
         5. No hagas commit, push ni despliegues salvo que yo te lo pida.\n\
         6. Al final, resume qué cambiaste y propón un mensaje corto para responderle al cliente.\n",
        project.name
    );
    let doc = document(&g, &placed, &instructions);
    let prompt_file = write_doc(&g, &placed, project, &doc)?;
    let cwd = project.default_cwd().ok_or("El proyecto no tiene carpeta.")?;
    let mut add_dirs = vec![PathBuf::from(&placed.dir)];
    let mcp_config = if project.remote.is_none() {
        add_dirs.extend(project.repositories.iter().map(|r| r.path.clone()).filter(|r| !r.starts_with(&cwd)));
        crate::servers_mcp_config(project)
    } else {
        None
    };
    Ok(AskPlan { prompt_file, cwd, add_dirs, mcp_config, project_name: Some(project.name.clone()), label: Some("Claude · Tarea WhatsApp".into()), model: None })
}

/// Keep the newest [`KEEP`] task folders.
fn prune(base: &Path) {
    let Ok(rd) = std::fs::read_dir(base) else { return };
    let mut dirs: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
    dirs.sort(); // names are timestamps
    let extra = dirs.len().saturating_sub(KEEP - 1);
    for d in dirs.into_iter().take(extra) {
        let _ = std::fs::remove_dir_all(d);
    }
}
