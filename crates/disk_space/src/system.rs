//! The rest of the machine: memory per program, installed programs and what starts with the
//! system. Reading is cheap and on demand (one registry walk, one process snapshot); nothing
//! here runs in the background.
//!
//! Startup items are switched off the way Task Manager does it: a value under
//! `Explorer\StartupApproved` whose first byte is odd means "disabled". The program's own entry
//! is never touched, so switching it back on restores it exactly.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Memory used by every process of one program.
#[derive(Clone, Debug, PartialEq)]
pub struct ProgramMemory {
    pub name: String,
    pub processes: usize,
    pub bytes: u64,
}

/// `(pid, exe name, bytes)` → one row per program (`Code.exe` ×15 → "Code"), biggest first.
pub fn group_memory(procs: Vec<(u32, String, u64)>) -> Vec<ProgramMemory> {
    let mut by: BTreeMap<String, ProgramMemory> = BTreeMap::new();
    for (_, exe, bytes) in procs {
        let name = exe.strip_suffix(".exe").or_else(|| exe.strip_suffix(".EXE")).unwrap_or(&exe).to_string();
        let e = by.entry(name.to_lowercase()).or_insert(ProgramMemory { name, processes: 0, bytes: 0 });
        e.processes += 1;
        e.bytes += bytes;
    }
    let mut v: Vec<_> = by.into_values().collect();
    v.sort_by_key(|p| std::cmp::Reverse(p.bytes));
    v
}

/// Physical memory (total, available) and the programs using it.
pub fn memory() -> (Option<(u64, u64)>, Vec<ProgramMemory>) {
    (platform::memory_status(), group_memory(platform::process_memory()))
}

/// An installed program.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Installed {
    pub name: String,
    pub publisher: String,
    pub version: String,
    /// What the installer declared (Windows `EstimatedSize`) or the measured bundle (macOS).
    pub bytes: Option<u64>,
    pub location: Option<PathBuf>,
    /// Command line of its uninstaller.
    pub uninstall: Option<String>,
}

impl Installed {
    /// `"C:"`, `"D:"`… where it is installed, when known.
    pub fn drive(&self) -> Option<String> {
        let s = self.location.as_ref()?.to_string_lossy().into_owned();
        let b = s.as_bytes();
        (b.len() >= 2 && b[1] == b':' && b[0].is_ascii_alphabetic()).then(|| format!("{}:", (b[0] as char).to_ascii_uppercase()))
    }
}

/// Uninstall entries (value name → text) → the programs a person would recognise: no system
/// components, updates or patches; one row per name (the biggest), biggest first.
pub fn installed_from(entries: Vec<BTreeMap<String, String>>) -> Vec<Installed> {
    let mut by: BTreeMap<String, Installed> = BTreeMap::new();
    for e in entries {
        let get = |k: &str| e.get(k).map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
        let Some(name) = get("DisplayName") else { continue };
        if get("SystemComponent").as_deref() == Some("1") || get("ParentKeyName").is_some() || get("ReleaseType").is_some_and(|t| t.contains("Update") || t.contains("Hotfix")) {
            continue;
        }
        let p = Installed {
            bytes: get("EstimatedSize").and_then(|v| v.parse::<u64>().ok()).map(|kb| kb * 1024),
            location: get("InstallLocation").map(|l| PathBuf::from(l.trim_matches('"'))),
            uninstall: get("UninstallString"),
            publisher: get("Publisher").unwrap_or_default(),
            version: get("DisplayVersion").unwrap_or_default(),
            name,
        };
        match by.get(&p.name.to_lowercase()) {
            Some(old) if old.bytes >= p.bytes => {}
            _ => {
                by.insert(p.name.to_lowercase(), p);
            }
        }
    }
    let mut v: Vec<_> = by.into_values().collect();
    v.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    v
}

#[cfg(windows)]
fn reg_text(values: Vec<(String, platform::RegValue)>) -> BTreeMap<String, String> {
    values
        .into_iter()
        .filter_map(|(k, v)| match v {
            platform::RegValue::Str(s) => Some((k, s)),
            platform::RegValue::Dword(d) => Some((k, d.to_string())),
            _ => None,
        })
        .collect()
}

#[cfg(windows)]
const UNINSTALL: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall";

/// Programs installed for this user or the whole machine.
pub fn installed_programs(cancel: &std::sync::atomic::AtomicBool) -> Vec<Installed> {
    #[cfg(windows)]
    {
        use platform::Hive;
        let _ = cancel;
        let mut entries = Vec::new();
        for (hive, path) in [(Hive::LocalMachine, UNINSTALL.to_string()), (Hive::LocalMachine, UNINSTALL.replace(r"Software\", r"Software\WOW6432Node\")), (Hive::CurrentUser, UNINSTALL.to_string())] {
            for key in platform::registry_subkeys(hive, &path) {
                entries.push(reg_text(platform::registry_values(hive, &format!(r"{path}\{key}"))));
            }
        }
        installed_from(entries)
    }
    #[cfg(target_os = "macos")]
    {
        let mut v: Vec<Installed> = std::fs::read_dir("/Applications")
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.path().extension().is_some_and(|x| x == "app"))
            .map(|e| {
                let path = e.path();
                Installed { name: path.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(), bytes: Some(crate::scan::measure(&path, cancel).bytes), location: Some(path), ..Default::default() }
            })
            .collect();
        v.sort_by(|a, b| b.bytes.cmp(&a.bytes));
        v
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let _ = cancel;
        Vec::new()
    }
}

/// Run a program's uninstaller (its own window asks the questions).
pub fn uninstall(p: &Installed) -> Result<(), String> {
    let Some(cmd) = p.uninstall.as_deref() else { return Err("Este programa no tiene desinstalador registrado.".into()) };
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // `cmd /C "<command line>"`: the uninstall string is a full command line, quotes and all.
        std::process::Command::new("cmd").raw_arg(format!("/C \"{cmd}\"")).spawn().map(|_| ()).map_err(|e| e.to_string())
    }
    #[cfg(not(windows))]
    {
        let _ = cmd;
        Err("Desinstalar desde aquí solo funciona en Windows.".into())
    }
}

/// Where a startup item is registered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StartupPlace {
    UserRun,
    MachineRun,
    MachineRun32,
    UserFolder,
    MachineFolder,
}

impl StartupPlace {
    /// Items for every user: switching them needs admin rights.
    pub fn needs_admin(self) -> bool {
        !matches!(self, StartupPlace::UserRun | StartupPlace::UserFolder)
    }

    /// Subkey of `Explorer\StartupApproved` Task Manager keeps their on/off state in.
    fn approved(self) -> &'static str {
        match self {
            StartupPlace::UserRun | StartupPlace::MachineRun => "Run",
            StartupPlace::MachineRun32 => "Run32",
            StartupPlace::UserFolder | StartupPlace::MachineFolder => "StartupFolder",
        }
    }
}

/// Something that starts when the user logs in.
#[derive(Clone, Debug, PartialEq)]
pub struct StartupItem {
    pub name: String,
    pub command: String,
    pub place: StartupPlace,
    pub enabled: bool,
}

/// Task Manager's on/off flag: no value or an even first byte (`02`) = on, odd (`03`) = off.
pub fn approved_enabled(value: Option<&[u8]>) -> bool {
    value.and_then(|b| b.first()).is_none_or(|f| f & 1 == 0)
}

/// The value Task Manager writes: first byte `02` (on) or `03` (off), then a timestamp it
/// doesn't need (zeros).
pub fn approved_value(enabled: bool) -> [u8; 12] {
    let mut v = [0u8; 12];
    v[0] = if enabled { 2 } else { 3 };
    v
}

#[cfg(windows)]
const APPROVED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved";

/// What starts with Windows for this user (empty on other systems).
pub fn startup_items() -> Vec<StartupItem> {
    #[cfg(windows)]
    {
        use platform::{Hive, RegValue};
        let hive_of = |p: StartupPlace| if p.needs_admin() { Hive::LocalMachine } else { Hive::CurrentUser };
        let approved = |p: StartupPlace| -> BTreeMap<String, Vec<u8>> {
            platform::registry_values(hive_of(p), &format!(r"{APPROVED}\{}", p.approved())).into_iter().filter_map(|(k, v)| if let RegValue::Binary(b) = v { Some((k, b)) } else { None }).collect()
        };
        let mut out = Vec::new();
        let run = r"Software\Microsoft\Windows\CurrentVersion\Run";
        for (place, path) in [(StartupPlace::UserRun, run.to_string()), (StartupPlace::MachineRun, run.to_string()), (StartupPlace::MachineRun32, run.replace(r"Software\", r"Software\WOW6432Node\"))] {
            let flags = approved(place);
            for (name, v) in platform::registry_values(hive_of(place), &path) {
                if let RegValue::Str(command) = v {
                    let enabled = approved_enabled(flags.get(&name).map(Vec::as_slice));
                    out.push(StartupItem { name, command, place, enabled });
                }
            }
        }
        let folders = [
            (StartupPlace::UserFolder, std::env::var_os("APPDATA").map(PathBuf::from)),
            (StartupPlace::MachineFolder, std::env::var_os("ProgramData").map(PathBuf::from)),
        ];
        for (place, base) in folders {
            let Some(dir) = base.map(|b| b.join(r"Microsoft\Windows\Start Menu\Programs\Startup")) else { continue };
            let flags = approved(place);
            for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
                let file = e.file_name().to_string_lossy().into_owned();
                if file.eq_ignore_ascii_case("desktop.ini") {
                    continue;
                }
                let enabled = approved_enabled(flags.get(&file).map(Vec::as_slice));
                let name = Path::new(&file).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or(file);
                out.push(StartupItem { name, command: e.path().display().to_string(), place, enabled });
            }
        }
        out.sort_by(|a, b| b.enabled.cmp(&a.enabled).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
        out
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}

/// Switch a startup item on or off, like Task Manager's Startup tab.
pub fn set_startup(item: &StartupItem, enabled: bool) -> Result<(), String> {
    if item.place.needs_admin() {
        return Err("Es de todo el equipo: necesita permisos de administrador. Usa el Administrador de tareas › Inicio.".into());
    }
    #[cfg(windows)]
    {
        // Folder items are keyed by file name (`Discord.lnk`), Run items by value name.
        let key = if item.place == StartupPlace::UserFolder { Path::new(&item.command).file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_else(|| item.name.clone()) } else { item.name.clone() };
        platform::registry_set_binary(platform::Hive::CurrentUser, &format!(r"{APPROVED}\{}", item.place.approved()), &key, &approved_value(enabled)).map_err(|e| e.to_string())
    }
    #[cfg(not(windows))]
    {
        let _ = enabled;
        Err("Solo en Windows por ahora.".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_is_grouped_per_program() {
        let g = group_memory(vec![(1, "Code.exe".into(), 100), (2, "Code.exe".into(), 50), (3, "code.exe".into(), 10), (4, "dwm.exe".into(), 120), (5, "zsh".into(), 5)]);
        assert_eq!(g[0], ProgramMemory { name: "Code".into(), processes: 3, bytes: 160 });
        assert_eq!(g[1].name, "dwm");
        assert_eq!(g[2].name, "zsh");
    }

    fn entry(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    #[test]
    fn installed_skips_components_and_updates_and_dedupes() {
        let v = installed_from(vec![
            entry(&[("DisplayName", "Microsoft Edge"), ("EstimatedSize", "3017728"), ("InstallLocation", r"C:\Program Files (x86)\Microsoft\Edge\Application")]),
            entry(&[("DisplayName", "Navicat"), ("EstimatedSize", "342016"), ("InstallLocation", "\"D:\\Navicat Premium 16\\\""), ("UninstallString", r#""D:\Navicat\unins000.exe""#)]),
            entry(&[("DisplayName", "Some Runtime"), ("SystemComponent", "1")]),
            entry(&[("DisplayName", "KB123"), ("ParentKeyName", "Office")]),
            entry(&[("DisplayName", "Security Update"), ("ReleaseType", "Security Update")]),
            entry(&[("DisplayName", "microsoft edge"), ("EstimatedSize", "10")]),
            entry(&[("EstimatedSize", "10")]),
        ]);
        let names: Vec<_> = v.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["Microsoft Edge", "Navicat"]);
        assert_eq!(v[0].bytes, Some(3017728 * 1024));
        assert_eq!(v[0].drive().as_deref(), Some("C:"));
        assert_eq!(v[1].drive().as_deref(), Some("D:"));
        assert!(v[1].uninstall.is_some());
    }

    #[test]
    fn startup_flags_match_task_manager() {
        assert!(approved_enabled(None));
        assert!(approved_enabled(Some(&[2, 0, 0])));
        assert!(approved_enabled(Some(&[6])));
        assert!(!approved_enabled(Some(&[3, 0, 0])));
        assert!(!approved_enabled(Some(&[7])));
        assert_eq!(approved_value(false)[0], 3);
        assert_eq!(approved_value(true)[0], 2);
        assert!(StartupPlace::MachineRun.needs_admin());
        assert!(!StartupPlace::UserFolder.needs_admin());
    }

    #[test]
    fn machine_items_are_never_written() {
        let item = StartupItem { name: "X".into(), command: "x.exe".into(), place: StartupPlace::MachineRun, enabled: true };
        assert!(set_startup(&item, false).is_err());
    }
}
