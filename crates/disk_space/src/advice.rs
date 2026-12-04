//! Asking Claude: about a folder no rule recognises ([`prompt`], answered with a small JSON
//! object), and about the whole machine ([`machine_prompt`], answered with a Markdown plan).
//!
//! Prompts carry metadata only: paths, sizes, counts, dates, program names and memory figures.
//! No file is read.

use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::time::SystemTime;

use serde::Deserialize;

use crate::human_size;
use crate::scan::{self, Entry};
use crate::system::{Installed, ProgramMemory, StartupItem};

/// What Claude thinks of a folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Verdict {
    /// Safe to remove: it comes back or is junk.
    Borrar,
    /// Depends on the user: look before removing.
    Revisar,
    /// Keep it: user data, an installed program, something the system needs.
    Conservar,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Advice {
    pub verdict: Verdict,
    /// What the folder is, in a sentence or two.
    pub what: String,
    /// Why that verdict.
    pub reason: String,
    /// How to get it back if removed (empty when it doesn't come back).
    #[serde(default)]
    pub regenerate: String,
    /// A safer command than deleting by hand, when the tool has one (`pip cache purge`).
    #[serde(default)]
    pub command: String,
}

/// What the prompt says about a folder.
#[derive(Clone, Debug, PartialEq)]
pub struct Summary {
    pub folder: Entry,
    pub biggest: Vec<Entry>,
    /// `(extension, files)`, most common first.
    pub extensions: Vec<(String, u64)>,
}

/// Measure `path` and its biggest children for the prompt.
pub fn summarize(path: &Path, cancel: &AtomicBool) -> Summary {
    let mut biggest = scan::children(path, cancel, |_| {});
    let folder_bytes = biggest.iter().map(|e| e.bytes).sum();
    let files = biggest.iter().map(|e| e.files).sum();
    let newest = biggest.iter().filter_map(|e| e.newest).max();
    let extensions = extensions(path, 4000);
    biggest.truncate(15);
    Summary { folder: Entry { path: path.to_path_buf(), bytes: folder_bytes, files, is_dir: true, newest }, biggest, extensions }
}

/// Extensions of the first `limit` files found under `dir`.
fn extensions(dir: &Path, limit: usize) -> Vec<(String, u64)> {
    let mut counts: HashMap<String, u64> = HashMap::new();
    let mut stack = vec![dir.to_path_buf()];
    let mut seen = 0;
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let Ok(t) = e.file_type() else { continue };
            if t.is_dir() {
                stack.push(e.path());
            } else if t.is_file() {
                let ext = e.path().extension().map(|x| x.to_string_lossy().to_lowercase()).unwrap_or_else(|| "(sin extensión)".into());
                *counts.entry(ext).or_default() += 1;
                seen += 1;
                if seen >= limit {
                    stack.clear();
                    break;
                }
            }
        }
    }
    let mut v: Vec<_> = counts.into_iter().collect();
    v.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    v.truncate(10);
    v
}

fn age(t: Option<SystemTime>, now: SystemTime) -> String {
    match t.and_then(|t| now.duration_since(t).ok()) {
        Some(d) => format!("hace {} días", d.as_secs() / 86_400),
        None => "desconocida".into(),
    }
}

/// The prompt for `claude -p`. `os` is shown to Claude ("Windows", "macOS", …).
pub fn prompt(s: &Summary, os: &str, now: SystemTime) -> String {
    let mut p = String::new();
    p.push_str("Eres un asistente que ayuda a liberar espacio en disco sin perder nada importante.\n");
    p.push_str(&format!("Sistema operativo: {os}.\n\n"));
    p.push_str(&format!("Carpeta: {}\n", s.folder.path.display()));
    p.push_str(&format!("Tamaño: {} en {} archivos. Última modificación: {}.\n\n", human_size(s.folder.bytes), s.folder.files, age(s.folder.newest, now)));
    p.push_str("Lo que más ocupa dentro:\n");
    for e in &s.biggest {
        p.push_str(&format!("- {}{} — {} ({} archivos, modificado {})\n", e.name(), if e.is_dir { "/" } else { "" }, human_size(e.bytes), e.files, age(e.newest, now)));
    }
    if !s.extensions.is_empty() {
        p.push_str("\nTipos de archivo más comunes: ");
        p.push_str(&s.extensions.iter().map(|(x, n)| format!("{x} ({n})")).collect::<Vec<_>>().join(", "));
        p.push('\n');
    }
    p.push_str(
        "\nSolo tienes estos datos (no leas ni abras archivos). Responde ÚNICAMENTE con un objeto JSON, sin texto antes ni después:\n\
{\"verdict\": \"borrar\" | \"revisar\" | \"conservar\", \"what\": \"qué es esta carpeta\", \"reason\": \"por qué\", \"regenerate\": \"cómo vuelve si se borra, o vacío\", \"command\": \"comando oficial para limpiarla si existe (p. ej. pip cache purge), o vacío\"}\n\
Usa \"borrar\" solo si es caché, salida de compilación, temporales o basura que se recrea sola. \
Usa \"conservar\" para datos personales, proyectos, programas instalados o cosas del sistema. \
Si dudas, \"revisar\". Escribe en español, frases cortas.\n",
    );
    p
}

/// Everything the whole-machine opinion looks at.
#[derive(Clone, Debug, Default)]
pub struct MachineReport {
    /// `(drive, free, total)`.
    pub drives: Vec<(String, u64, u64)>,
    /// `(total, available)`.
    pub memory: Option<(u64, u64)>,
    pub programs_memory: Vec<ProgramMemory>,
    /// What the disk search found: `(what, path, bytes)`. Empty if no search ran.
    pub findings: Vec<(String, String, u64)>,
    pub installed: Vec<Installed>,
    pub startup: Vec<StartupItem>,
}

/// The prompt for the "Opinión de Claude" tab: a prioritised plan in Markdown.
pub fn machine_prompt(r: &MachineReport, os: &str) -> String {
    let mut p = String::new();
    p.push_str("Eres un técnico que ayuda a una persona a dejar su computadora liviana: liberar disco (sobre todo la unidad del sistema), bajar el uso de RAM y quitar lo que no necesita, sin perder nada importante.\n");
    p.push_str(&format!("Sistema operativo: {os}.\n\n## Unidades\n"));
    for (d, free, total) in &r.drives {
        p.push_str(&format!("- {d} {} libres de {} ({} usados)\n", human_size(*free), human_size(*total), human_size(total - free)));
    }
    if let Some((total, avail)) = r.memory {
        p.push_str(&format!("\n## Memoria\n{} en total, {} libres ahora. Programas que más usan:\n", human_size(total), human_size(avail)));
        for m in r.programs_memory.iter().take(25) {
            p.push_str(&format!("- {} — {} ({} procesos)\n", m.name, human_size(m.bytes), m.processes));
        }
    }
    if r.findings.is_empty() {
        p.push_str("\n## Disco\nNo se hizo la búsqueda de carpetas; básate en el resto.\n");
    } else {
        p.push_str("\n## Carpetas encontradas en disco\n");
        for (what, path, bytes) in r.findings.iter().take(40) {
            p.push_str(&format!("- {} — {what} — {path}\n", human_size(*bytes)));
        }
    }
    p.push_str("\n## Programas instalados (los más grandes)\n");
    for i in r.installed.iter().take(60) {
        let size = i.bytes.map(human_size).unwrap_or_else(|| "tamaño desconocido".into());
        let drive = i.drive().map(|d| format!(" en {d}")).unwrap_or_default();
        let publisher = if i.publisher.is_empty() { String::new() } else { format!(" ({})", i.publisher) };
        p.push_str(&format!("- {} — {size}{drive}{publisher}\n", i.name));
    }
    if !r.startup.is_empty() {
        p.push_str("\n## Se abren al iniciar sesión\n");
        for s in &r.startup {
            let state = if s.enabled { "activo" } else { "desactivado" };
            let scope = if s.place.needs_admin() { " (de todo el equipo)" } else { "" };
            p.push_str(&format!("- {} — {state}{scope}\n", s.name));
        }
    }
    p.push_str(
        "\nCon SOLO estos datos (no ejecutes nada ni leas archivos), escribe en español un plan en Markdown, de lo que más libera a lo que menos:\n\
1. **Borrar ya**: lo que se puede quitar sin riesgo, con cuánto libera.\n\
2. **Mover a otra unidad**: qué conviene sacar de la unidad del sistema y cómo (ajuste del programa, reinstalar en otra unidad, cambiar la carpeta de sincronización).\n\
3. **Desinstalar si no lo usas**: programas duplicados o que no parecen de trabajo.\n\
4. **RAM y arranque**: qué cerrar o quitar del inicio y por qué.\n\
Sé concreto: nombra la carpeta o el programa, los GB y el paso exacto. No repitas los datos sin opinar. \
Avisa cuando algo pueda ser de la empresa (antivirus, agentes de administración remota) para no tocarlo. Frases cortas, sin introducción.\n",
    );
    p
}

/// The advice in Claude's answer: the first `{…}` object that parses.
pub fn parse(text: &str) -> Option<Advice> {
    let start = text.find('{')?;
    let end = text.rfind('}')?;
    if end < start {
        return None;
    }
    serde_json::from_str(&text[start..=end]).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testdir::TestDir;
    use std::time::Duration;

    #[test]
    fn machine_prompt_has_every_section_and_caps_long_lists() {
        use crate::system::StartupPlace;
        let r = MachineReport {
            drives: vec![("C:".into(), 100 << 30, 447 << 30)],
            memory: Some((16 << 30, 5 << 30)),
            programs_memory: (0..40).map(|i| ProgramMemory { name: format!("p{i}"), processes: 1, bytes: 1 << 20 }).collect(),
            findings: vec![("Papelera de reciclaje".into(), r"C:\$Recycle.Bin".into(), 14 << 30)],
            installed: vec![Installed { name: "Steam".into(), bytes: Some(1 << 30), location: Some(r"C:\Steam".into()), ..Default::default() }],
            startup: vec![StartupItem { name: "Discord".into(), command: String::new(), place: StartupPlace::UserRun, enabled: false }],
        };
        let p = machine_prompt(&r, "Windows");
        assert!(p.contains("- C: 100 GB libres de 447 GB"));
        assert!(p.contains("- p24 —") && !p.contains("- p25 —"), "memory list capped at 25");
        assert!(p.contains("14.0 GB — Papelera de reciclaje"));
        assert!(p.contains("- Steam — 1.0 GB en C:"));
        assert!(p.contains("- Discord — desactivado"));
        assert!(!machine_prompt(&MachineReport::default(), "Windows").contains("Se abren al iniciar"));
    }

    #[test]
    fn parse_accepts_fenced_or_bare_json() {
        let a = parse("```json\n{\"verdict\":\"borrar\",\"what\":\"Caché de pip\",\"reason\":\"Se vuelve a bajar\",\"command\":\"pip cache purge\"}\n```").unwrap();
        assert_eq!(a.verdict, Verdict::Borrar);
        assert_eq!(a.command, "pip cache purge");
        assert_eq!(a.regenerate, "");
        assert_eq!(parse(r#"{"verdict":"conservar","what":"Fotos","reason":"Personales"}"#).unwrap().verdict, Verdict::Conservar);
        assert!(parse("No sé").is_none());
        assert!(parse(r#"{"verdict":"quemar","what":"","reason":""}"#).is_none());
    }

    #[test]
    fn prompt_lists_biggest_entries_and_never_contents() {
        let t = TestDir::new();
        t.file("cache/blob.bin", 4096);
        t.file("cache/secret.txt", 10);
        t.file("notes.txt", 10);
        let s = summarize(t.path(), &AtomicBool::new(false));
        assert_eq!(s.folder.files, 3);
        assert_eq!(s.biggest[0].name(), "cache");
        assert!(s.extensions.contains(&("txt".to_string(), 2)));
        let p = prompt(&s, "Windows", SystemTime::now() + Duration::from_secs(3 * 86_400));
        assert!(p.contains("- cache/"));
        assert!(p.contains("hace 3 días"));
        assert!(p.contains("txt (2)"));
        assert!(!p.contains("xxxxxxxxxx"), "file bytes never reach the prompt");
    }
}
