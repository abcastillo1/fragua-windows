//! "Tarea para Claude" in a WhatsApp chat: the user marks the first and last message of what a
//! client asked for and picks the project; everything in between (text, pictures, videos,
//! documents, voice notes with their transcription) becomes a task folder with a `TAREA.md`,
//! and a Claude Code session opens in the project to work on it (DECISIONS.md D22).
//!
//! In a remote project the folder is uploaded to the server (`~/.fragua/tareas/…`), where its
//! Claude session runs.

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
pub fn messages(jid: &str, a: &str, b: &str) -> Result<Vec<ChatMessage>, String> {
    let store = WhatsApp::global().store();
    let ma = store.message(jid, a).ok_or("No encontré el mensaje de inicio.")?;
    let mb = store.message(jid, b).ok_or("No encontré el mensaje final.")?;
    let all = store.messages_from(jid, ma.ts.min(mb.ts));
    task::range(&all, a, b).ok_or_else(|| "No pude armar el rango de mensajes.".into())
}

/// Blocking: downloads media, transcribes voice notes, writes the folder and, for a remote
/// project, uploads it.
pub fn prepare(jid: &str, a: &str, b: &str, project: &workspace_state::Project) -> Result<AskPlan, String> {
    let wa = WhatsApp::global();
    let store = wa.store();
    let mut msgs = messages(jid, a, b)?;
    let chat_name = store.display_name(jid);

    let base = workspace_state::state_dir().join("wa-tasks");
    prune(&base);
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S").to_string();
    let dir = base.join(&stamp);
    let files_dir = dir.join("archivos");
    std::fs::create_dir_all(&files_dir).map_err(|e| e.to_string())?;

    // Voice notes need whisper: wait for its first-run setup instead of skipping them.
    let has_voice = msgs.iter().any(|m| matches!(m.kind, MsgKind::Voice | MsgKind::Audio));
    if has_voice && !whatsapp::transcribe::available() {
        let _ = whatsapp::transcribe::ensure();
    }
    let work = whatsapp::data_dir().join("tmp");
    let mut lines = Vec::new();
    let mut copied: Vec<(PathBuf, String)> = Vec::new(); // (local file, name in archivos/)
    let mut missing = 0;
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

    // Where the folder is for Claude: here, or on the server of a remote project.
    let (task_dir, mcp_config, oversized) = match &project.remote {
        Some(remote) => {
            let conn = crate::remote_project::conn(&remote.server)?;
            let home = conn.home().map_err(|e| e.to_string())?;
            let rdir = format!("{}/.fragua/tareas/{stamp}", home.trim_end_matches('/'));
            conn.mkdir(&format!("{rdir}/archivos")).map_err(|e| e.to_string())?;
            let mut oversized = Vec::new();
            for (local, name) in &copied {
                if std::fs::metadata(local).map(|m| m.len()).unwrap_or(0) > MAX_UPLOAD {
                    oversized.push(format!("archivos/{name} (en mi computadora: {})", local.display()));
                    continue;
                }
                let data = std::fs::read(local).map_err(|e| e.to_string())?;
                conn.write(&format!("{rdir}/archivos/{name}"), &data).map_err(|e| format!("subiendo {name}: {e}"))?;
            }
            (rdir, None, oversized)
        }
        None => (dir.display().to_string(), crate::servers_mcp_config(project), Vec::new()),
    };

    let (n, visual, voice, docs) = task::counts(&msgs);
    let mut p = format!(
        "# Tarea desde WhatsApp — {chat_name}\n\n\
         Mi cliente me pidió esto por WhatsApp. Abajo está la conversación completa de la tarea ({n} mensajes: {visual} imágenes/videos, {voice} audios, {docs} documentos). \
         Los archivos están en `{task_dir}/archivos/`; las notas de voz vienen transcritas.\n\n\
         Proyecto: **{}**\n\n\
         ## Cómo trabajarla\n\
         1. Lee TODO antes de empezar: cada mensaje y cada imagen o documento (ábrelos con Read). Las capturas suelen mostrar el error o cómo debe quedar.\n\
         2. Investiga el proyecto (código, README, CLAUDE.md, docs, historial de git) para ubicar dónde va el cambio.\n\
         3. Antes de editar, dame en pocas líneas lo que entendiste que pide el cliente y tu plan. Si algo es ambiguo o falta información, pregúntame en vez de suponer.\n\
         4. Implementa siguiendo la arquitectura y el estilo que ya tiene el proyecto, y verifica (tests, build o lo que aplique).\n\
         5. No hagas commit, push ni despliegues salvo que yo te lo pida.\n\
         6. Al final, resume qué cambiaste y propón un mensaje corto para responderle al cliente.\n",
        project.name
    );
    if missing > 0 {
        p.push_str(&format!("\nNota: {missing} archivo(s) no se pudieron descargar de WhatsApp.\n"));
    }
    if !oversized.is_empty() {
        p.push_str("\nNo subí al servidor estos archivos por su tamaño:\n");
        for o in &oversized {
            p.push_str(&format!("- {o}\n"));
        }
    }
    p.push_str(&format!("\n## Conversación (\"Yo\" soy yo)\n\nChat: {chat_name}\n\n"));
    p.push_str(&lines.join("\n"));
    p.push('\n');

    let local_md = dir.join("TAREA.md");
    std::fs::write(&local_md, &p).map_err(|e| e.to_string())?;
    let prompt_file = match &project.remote {
        Some(remote) => {
            let conn = crate::remote_project::conn(&remote.server)?;
            let f = format!("{task_dir}/TAREA.md");
            conn.write(&f, p.as_bytes()).map_err(|e| e.to_string())?;
            PathBuf::from(f)
        }
        None => local_md,
    };

    let cwd = project.default_cwd().ok_or("El proyecto no tiene carpeta.")?;
    let mut add_dirs = vec![PathBuf::from(&task_dir)];
    if project.remote.is_none() {
        add_dirs.extend(project.repositories.iter().map(|r| r.path.clone()).filter(|r| !r.starts_with(&cwd)));
    }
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
