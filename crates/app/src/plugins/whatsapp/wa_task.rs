//! "Tarea para Claude" in a WhatsApp chat: the user marks the first and last message of what a
//! client asked for and picks the project; everything in between (text, pictures, videos,
//! documents, voice notes with their transcription) becomes a task folder with a `TAREA.md`,
//! and a Claude Code session opens in the project to work on it (DECISIONS.md D22).
//!
//! Each task gets its own git worktree on a new `fragua/wa-…` branch (like the automatic ones),
//! with the task folder inside it (`.fragua-tarea/`, ignored by git): the project's own folder
//! is never touched and the task can be reviewed or thrown away from "Tareas de clientes". A
//! project that isn't a git repository falls back to working in place. In a remote project all
//! of it lives on the server. [`gather`] and [`place_in`] are shared with `wa_auto`.

use std::path::{Path, PathBuf};

use chrono::{Local, TimeZone};
use whatsapp::{ChatMessage, MsgKind, WhatsApp, task};

use crate::launcher::ProjectAction;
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

/// The older conversations the replies in `msgs` point to ([`task::quoted_threads`]).
pub fn quoted_threads(wa: &WhatsApp, jid: &str, msgs: &[ChatMessage]) -> Vec<ChatMessage> {
    let store = wa.store();
    let Some(oldest) = task::quoted_outside(msgs).iter().filter_map(|id| store.message(jid, id)).map(|m| m.ts).min() else {
        return Vec::new();
    };
    // From a while before the oldest quoted message, so the ones before it are there too.
    let history = store.messages_from(jid, oldest - 6 * 3600);
    task::quoted_threads(&history, msgs)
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
    /// Older messages (before the range) the client replied to, one Markdown line each.
    pub cited: Vec<String>,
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
    // Conversations the client replied to that are older than the range: part of the context.
    let mut cited = quoted_threads(wa, jid, &msgs);
    let tag_of = |id: &str| -> Option<String> {
        if let Some(i) = msgs.iter().position(|m| m.id == id) {
            return Some((i + 1).to_string());
        }
        cited.iter().position(|m| m.id == id).map(|i| format!("C{}", i + 1))
    };
    let tags: Vec<Option<String>> = msgs.iter().chain(cited.iter()).map(|m| m.quoted.as_ref().and_then(|q| tag_of(&q.id))).collect();
    let (mut lines, mut cited_lines, mut copied, mut missing) = (Vec::new(), Vec::new(), Vec::new(), 0);
    let n_msgs = msgs.len();
    for (i, m) in msgs.iter_mut().chain(cited.iter_mut()).enumerate() {
        let (tag, file_tag) = if i < n_msgs { ((i + 1).to_string(), format!("{:02}", i + 1)) } else { (format!("C{}", i - n_msgs + 1), format!("C{}", i - n_msgs + 1)) };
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
                    let name = task::file_name(&file_tag, m, &ext);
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
        let l = task::line(m, &tag, file.as_deref(), &when(m.ts), tags[i].as_deref());
        if i < n_msgs { lines.push(l) } else { cited_lines.push(l) }
    }
    let name = dir.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    Ok(Gathered { dir: dir.to_path_buf(), name, chat_name: store.display_name(jid), lines, cited: cited_lines, copied, missing, counts: task::counts(&msgs) })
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
    let home = crate::remote_project::conn(&remote.server)?.home().map_err(|e| e.to_string())?;
    place_in(g, project, &format!("{}/.fragua/{sub}/{}", home.trim_end_matches('/'), g.name))
}

/// Put the gathered files in `rdir` (a local folder, or one on the project's server).
pub fn place_in(g: &Gathered, project: &workspace_state::Project, rdir: &str) -> Result<Placed, String> {
    let Some(remote) = &project.remote else {
        let files = Path::new(rdir).join("archivos");
        std::fs::create_dir_all(&files).map_err(|e| e.to_string())?;
        for (local, name) in &g.copied {
            std::fs::copy(local, files.join(name)).map_err(|e| format!("copiando {name}: {e}"))?;
        }
        return Ok(Placed { dir: rdir.to_string(), oversized: Vec::new() });
    };
    let rdir = rdir.to_string();
    let conn = crate::remote_project::conn(&remote.server)?;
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
    if !g.cited.is_empty() {
        p.push_str("\n## Conversaciones anteriores a las que se respondió\n\nNo están en el rango, pero hay mensajes que les responden (\"respondiendo a #C…\"). Por cada mensaje citado van los dos anteriores y los que lo siguieron en ese mismo intercambio: la respuesta puede referirse a todo eso, no solo al mensaje citado.\n\n");
        p.push_str(&g.cited.join("\n"));
        p.push('\n');
    }
    p
}

/// Write `TAREA.md` locally and next to the placed files. Returns the path Claude reads it from.
pub fn write_doc(g: &Gathered, placed: &Placed, project: &workspace_state::Project, doc: &str) -> Result<PathBuf, String> {
    std::fs::write(g.dir.join("TAREA.md"), doc).map_err(|e| e.to_string())?;
    let f = if project.remote.is_some() { format!("{}/TAREA.md", placed.dir) } else { Path::new(&placed.dir).join("TAREA.md").display().to_string() };
    write_file(project, &f, doc.as_bytes())?;
    Ok(PathBuf::from(f))
}

/// Write `path` on this computer or, for a remote project, on its server.
pub fn write_file(project: &workspace_state::Project, path: &str, data: &[u8]) -> Result<(), String> {
    match &project.remote {
        Some(remote) => crate::remote_project::conn(&remote.server)?.write(path, data).map_err(|e| e.to_string()),
        None => std::fs::write(path, data).map_err(|e| e.to_string()),
    }
}

/// Blocking: gathers, makes the task's worktree (and books it in "Tareas de clientes"), uploads
/// for a remote project, and returns the terminal to open.
/// `note`: what I add for Claude (empty: nothing).
pub fn prepare(wa: &WhatsApp, jid: &str, a: &str, b: &str, project: &workspace_state::Project, note: &str) -> Result<ProjectAction, String> {
    let base = workspace_state::state_dir().join("wa-tasks");
    prune(&base);
    // Unique even for two tasks in the same second (folder, branch and task id use it).
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S").to_string();
    let mut id = stamp.clone();
    let mut n = 1;
    while base.join(&id).exists() {
        n += 1;
        id = format!("{stamp}-{n}");
    }
    let dir = base.join(&id);
    let g = gather(wa, jid, a, b, &dir)?;
    let title = format!("Tarea de {}", g.chat_name);
    let branch = whatsapp::autotask::branch_name(&id, &title);
    // Not a git repository: in place, as before.
    let wt = crate::wa_auto::make_worktree(project, &id, &branch).ok();
    // The task is only booked at the end: if a step fails before that, take the worktree and
    // its branch away, or nothing would ever list them to be discarded.
    let res = prepare_in(wa, jid, a, b, project, &id, &g, &title, &branch, wt.as_ref(), note);
    if res.is_err()
        && let Some((repo, root, _)) = &wt
    {
        let _ = crate::wa_auto::remove_worktree(Some(project), repo, root, &branch);
    }
    res
}

#[allow(clippy::too_many_arguments)]
fn prepare_in(
    wa: &WhatsApp,
    jid: &str,
    a: &str,
    b: &str,
    project: &workspace_state::Project,
    id: &str,
    g: &Gathered,
    title: &str,
    branch: &str,
    wt: Option<&(String, String, String)>,
    note: &str,
) -> Result<ProjectAction, String> {
    let (id, g, title, branch, wt) = (id.to_string(), g, title.to_string(), branch.to_string(), wt.cloned());
    let remote = project.remote.is_some();
    let placed = match &wt {
        Some((_, root, _)) => place_in(&g, project, &crate::wa_auto::evidence_dir(root, remote))?,
        None => place(&g, project, "tareas")?,
    };
    let where_ = match &wt {
        Some(_) => format!(
            "Trabajas en una copia aparte del proyecto (git worktree) en la rama `{branch}`: el trabajo del programador no se toca. \
             La carpeta `{}` (ignorada por git) es de esta tarea: ahí están el pedido y los archivos del cliente, y ahí guardas la evidencia de que quedó hecho (capturas, salidas de tests o build, notas) en `evidencia/`.\n\n",
            crate::wa_auto::EVIDENCE
        ),
        None => String::new(),
    };
    // My own indications go first: they take priority over the general steps below.
    let mine = if note.trim().is_empty() { String::new() } else { format!("## Indicaciones mías (tienen prioridad)\n\n{}\n\n", note.trim()) };
    let instructions = format!(
        "Proyecto: **{}**\n\n{mine}{where_}\
         ## Cómo trabajarla\n\
         1. Lee TODO antes de empezar: cada mensaje y cada imagen o documento (ábrelos con Read). Las capturas suelen mostrar el error o cómo debe quedar.\n\
         2. Investiga el proyecto (código, README, CLAUDE.md, docs, historial de git) para ubicar dónde va el cambio.\n\
         3. Antes de editar, dame en pocas líneas lo que entendiste que pide el cliente y tu plan. Si algo es ambiguo o falta información, pregúntame en vez de suponer.\n\
         4. Implementa siguiendo la arquitectura y el estilo que ya tiene el proyecto, y verifica (tests, build o lo que aplique).\n\
         5. No hagas commit, push ni despliegues salvo que yo te lo pida.\n\
         6. Al final, resume qué cambiaste y propón un mensaje corto para responderle al cliente, escrito como lo escribiría yo (ver \"MI FORMA DE ESCRIBIR\").\n{}",
        project.name,
        crate::wa_reply::my_style(wa, jid)
    );
    let doc = document(&g, &placed, &instructions);
    let prompt_file = write_doc(&g, &placed, project, &doc)?;
    let cwd = match &wt {
        Some((_, _, cwd)) => PathBuf::from(cwd),
        None if remote => PathBuf::from(&project.remote.as_ref().map(|r| r.path.clone()).unwrap_or_default()),
        None => project.default_cwd().ok_or("El proyecto no tiene carpeta.")?,
    };
    let mut add_dirs = vec![PathBuf::from(&placed.dir)];
    let mcp_config = if remote {
        None
    } else {
        add_dirs.extend(project.repositories.iter().map(|r| r.path.clone()).filter(|r| wt.is_some() || !r.starts_with(&cwd)));
        crate::servers_mcp_config(project)
    };
    if let Some((repo, root, wcwd)) = &wt {
        crate::wa_auto::add(crate::wa_auto::AutoTask {
            id: id.clone(),
            account: wa.account().to_string(),
            chat: jid.to_string(),
            chat_name: g.chat_name.clone(),
            project: project.id.clone(),
            project_name: project.name.clone(),
            start: a.to_string(),
            end: b.to_string(),
            title,
            summary: "Tarea marcada a mano: Claude la trabaja contigo en la terminal.".into(),
            created: whatsapp::store::now(),
            status: crate::wa_auto::Status::Ready,
            branch: Some(branch.clone()),
            repo: Some(repo.clone()),
            worktree: Some(root.clone()),
            cwd: Some(wcwd.clone()),
            remote,
            session: None,
            result: None,
            changed: Vec::new(),
        });
    }
    let plan = AskPlan { prompt_file, cwd: cwd.clone(), add_dirs, mcp_config, project_name: Some(project.name.clone()), label: Some("Claude · Tarea WhatsApp".into()), model: None };
    let line = crate::wa_reply::ask_command(&plan, cfg!(windows) && !remote);
    Ok(ProjectAction::InDir { dir: cwd.display().to_string(), line, label: format!("Claude · Tarea · {}", project.name) })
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
