//! What a folder is and whether it can go.
//!
//! Two sources: folders recognised by their name plus a marker next to them (`target` beside a
//! `Cargo.toml`, `node_modules` beside a `package.json`, …), and well-known cache locations
//! in the user's home (pip, npm, Gradle, NuGet, Yarn, Cargo, the temp folder).

use std::path::{Path, PathBuf};

/// How safe removing a folder is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Safety {
    /// Build output or a download cache: comes back by itself (next build, next install).
    Regenerable,
    /// Might hold something the user wants (emulator images, a generic cache, old files):
    /// shown, but removed to the Trash and only after asking.
    Review,
}

/// A kind of folder the rules know.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    RustTarget,
    NodeModules,
    JsBuildCache,
    PythonCache,
    GradleBuild,
    DotnetBuild,
    CacheDirTag,
    PipCache,
    NpmCache,
    YarnCache,
    GradleCache,
    MavenRepo,
    NugetPackages,
    CargoRegistry,
    TempFolder,
    AndroidAvd,
    UserCache,
}

impl Kind {
    pub fn safety(self) -> Safety {
        match self {
            Kind::AndroidAvd | Kind::UserCache => Safety::Review,
            _ => Safety::Regenerable,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Kind::RustTarget => "Compilación de Rust (target)",
            Kind::NodeModules => "Dependencias de Node (node_modules)",
            Kind::JsBuildCache => "Caché de build web",
            Kind::PythonCache => "Caché de Python",
            Kind::GradleBuild => "Compilación de Gradle (build)",
            Kind::DotnetBuild => "Compilación de .NET (bin/obj)",
            Kind::CacheDirTag => "Carpeta marcada como caché",
            Kind::PipCache => "Caché de pip",
            Kind::NpmCache => "Caché de npm",
            Kind::YarnCache => "Caché de Yarn",
            Kind::GradleCache => "Caché de Gradle",
            Kind::MavenRepo => "Repositorio local de Maven",
            Kind::NugetPackages => "Paquetes de NuGet",
            Kind::CargoRegistry => "Registro de Cargo",
            Kind::TempFolder => "Archivos temporales",
            Kind::AndroidAvd => "Emuladores de Android",
            Kind::UserCache => "Cachés de programas (.cache)",
        }
    }

    /// Why it is (or may be) safe to remove.
    pub fn reason(self) -> &'static str {
        match self {
            Kind::RustTarget => "Lo genera `cargo build`; guarda dependencias compiladas y cachés incrementales que crecen sin límite.",
            Kind::NodeModules => "Lo genera `npm install` / `pnpm install` / `yarn` a partir de package.json y el lockfile.",
            Kind::JsBuildCache => "Salida y caché del bundler (Next, Nuxt, Turbo, Parcel, Svelte); se rehace en el próximo build.",
            Kind::PythonCache => "Bytecode y cachés de herramientas de Python; se recrean solos.",
            Kind::GradleBuild => "Salida de Gradle / Android Studio; se rehace al compilar.",
            Kind::DotnetBuild => "Salida de `dotnet build` / Visual Studio; se rehace al compilar.",
            Kind::CacheDirTag => "La propia herramienta la marcó como caché (CACHEDIR.TAG).",
            Kind::PipCache => "Paquetes descargados por pip; se vuelven a bajar si hacen falta.",
            Kind::NpmCache => "Paquetes descargados por npm; se vuelven a bajar si hacen falta.",
            Kind::YarnCache => "Paquetes descargados por Yarn; se vuelven a bajar si hacen falta.",
            Kind::GradleCache => "Dependencias y distribuciones descargadas por Gradle.",
            Kind::MavenRepo => "Dependencias descargadas por Maven; se vuelven a bajar.",
            Kind::NugetPackages => "Paquetes descargados por NuGet; se restauran con `dotnet restore`.",
            Kind::CargoRegistry => "Código fuente de crates descargados; Cargo los vuelve a bajar.",
            Kind::TempFolder => "Temporales de programas; lo que esté en uso no se borra.",
            Kind::AndroidAvd => "Discos de los emuladores: borrarlos pierde apps y datos instalados en ellos.",
            Kind::UserCache => "Cachés de varios programas; casi siempre se recrean, pero conviene mirar qué hay.",
        }
    }

    /// How it comes back, for the confirmation.
    pub fn regenerate(self) -> &'static str {
        match self {
            Kind::RustTarget => "cargo build",
            Kind::NodeModules => "npm install (o pnpm / yarn)",
            Kind::JsBuildCache => "el próximo build",
            Kind::PythonCache => "solo, al ejecutar",
            Kind::GradleBuild => "gradle build / compilar en Android Studio",
            Kind::DotnetBuild => "dotnet build",
            Kind::CacheDirTag => "la herramienta que la creó",
            Kind::PipCache | Kind::NpmCache | Kind::YarnCache | Kind::GradleCache | Kind::MavenRepo | Kind::NugetPackages | Kind::CargoRegistry => "se descarga de nuevo al instalar",
            Kind::TempFolder => "no hace falta",
            Kind::AndroidAvd => "crear el emulador de nuevo en Android Studio",
            Kind::UserCache => "depende del programa",
        }
    }
}

fn has(dir: &Path, name: &str) -> bool {
    dir.join(name).exists()
}

fn has_ext(dir: &Path, ext: &str) -> bool {
    std::fs::read_dir(dir).into_iter().flatten().flatten().any(|e| e.path().extension().is_some_and(|x| x.eq_ignore_ascii_case(ext)))
}

/// Folder recognised by its name and what sits next to it (inside a project tree).
pub fn classify_dir(path: &Path) -> Option<Kind> {
    let name = path.file_name()?.to_str()?;
    let parent = path.parent()?;
    if has(path, "CACHEDIR.TAG") {
        return Some(if name == "target" { Kind::RustTarget } else { Kind::CacheDirTag });
    }
    match name {
        "target" if has(parent, "Cargo.toml") => Some(Kind::RustTarget),
        "node_modules" if has(parent, "package.json") => Some(Kind::NodeModules),
        ".next" | ".nuxt" | ".turbo" | ".parcel-cache" | ".svelte-kit" | ".angular" if has(parent, "package.json") => Some(Kind::JsBuildCache),
        "__pycache__" | ".pytest_cache" | ".mypy_cache" | ".ruff_cache" | ".tox" => Some(Kind::PythonCache),
        "build" | ".gradle" if ["build.gradle", "build.gradle.kts", "settings.gradle", "settings.gradle.kts"].iter().any(|f| has(parent, f)) => Some(Kind::GradleBuild),
        "bin" | "obj" if has_ext(parent, "csproj") || has_ext(parent, "fsproj") || has_ext(parent, "vbproj") => Some(Kind::DotnetBuild),
        _ => None,
    }
}

/// Folders never walked into when looking for regenerable folders: version control, the OS's
/// own trees, other mounted volumes (macOS `/Volumes`) and per-user app data (its caches are
/// found by location, [`Places::known_caches`]).
pub fn skip_walk(name: &str) -> bool {
    matches!(
        name,
        ".git" | ".hg" | ".svn"
            | "$RECYCLE.BIN" | "$Recycle.Bin" | "System Volume Information" | "Windows" | "Windows.old" | "$WinREAgent" | "Recovery" | "PerfLogs"
            | "Program Files" | "Program Files (x86)" | "ProgramData" | "AppData"
            | "Library" | "System" | "private" | "dev" | "proc" | "sys" | "Volumes"
    )
}

/// Where the well-known caches live for this user.
pub struct Places {
    pub home: PathBuf,
    /// `%LOCALAPPDATA%` on Windows, `~/Library/Caches` on macOS, `~/.cache` elsewhere.
    pub local_data: PathBuf,
    pub temp: PathBuf,
}

impl Places {
    pub fn current() -> Self {
        let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")).map(PathBuf::from).unwrap_or_default();
        let local_data = if cfg!(windows) {
            std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(|| home.join("AppData/Local"))
        } else if cfg!(target_os = "macos") {
            home.join("Library/Caches")
        } else {
            std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from).unwrap_or_else(|| home.join(".cache"))
        };
        Places { home, local_data, temp: std::env::temp_dir() }
    }

    /// Cache folders that exist. Candidates go from the most specific path to the broadest, and
    /// one overlapping a folder already taken is skipped, so no byte is counted twice.
    pub fn known_caches(&self) -> Vec<(PathBuf, Kind)> {
        let (h, l) = (&self.home, &self.local_data);
        let candidates = [
            (l.join("pip").join("cache"), Kind::PipCache),
            (l.join("pip"), Kind::PipCache),
            (h.join(".cache").join("pip"), Kind::PipCache),
            (l.join("npm-cache"), Kind::NpmCache),
            (h.join(".npm").join("_cacache"), Kind::NpmCache),
            (l.join("Yarn").join("Cache"), Kind::YarnCache),
            (l.join("Yarn"), Kind::YarnCache),
            (h.join(".gradle").join("caches"), Kind::GradleCache),
            (h.join(".gradle").join("wrapper").join("dists"), Kind::GradleCache),
            (h.join(".m2").join("repository"), Kind::MavenRepo),
            (h.join(".nuget").join("packages"), Kind::NugetPackages),
            (h.join(".cargo").join("registry"), Kind::CargoRegistry),
            (h.join(".android").join("avd"), Kind::AndroidAvd),
            (h.join(".cache"), Kind::UserCache),
            (self.temp.clone(), Kind::TempFolder),
        ];
        let mut taken: Vec<(PathBuf, Kind)> = Vec::new();
        for (p, kind) in candidates {
            if p.is_dir() && !taken.iter().any(|(t, _)| t.starts_with(&p) || p.starts_with(t)) {
                taken.push((p, kind));
            }
        }
        taken
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testdir::TestDir;

    #[test]
    fn build_folders_need_their_project_marker() {
        let t = TestDir::new();
        t.file("rust/Cargo.toml", 1);
        t.dir("rust/target/debug");
        t.dir("plain/target");
        t.file("web/package.json", 1);
        t.dir("web/node_modules/x");
        t.dir("web/.next");
        t.dir("loose/node_modules");
        assert_eq!(classify_dir(&t.path().join("rust/target")), Some(Kind::RustTarget));
        assert_eq!(classify_dir(&t.path().join("plain/target")), None);
        assert_eq!(classify_dir(&t.path().join("web/node_modules")), Some(Kind::NodeModules));
        assert_eq!(classify_dir(&t.path().join("web/.next")), Some(Kind::JsBuildCache));
        assert_eq!(classify_dir(&t.path().join("loose/node_modules")), None);
    }

    #[test]
    fn gradle_dotnet_python_and_cachedir_tag() {
        let t = TestDir::new();
        t.file("app/build.gradle.kts", 1);
        t.dir("app/build");
        t.file("cs/App.csproj", 1);
        t.dir("cs/obj");
        t.dir("py/__pycache__");
        t.file("tool-cache/CACHEDIR.TAG", 1);
        t.file("other/target/CACHEDIR.TAG", 1);
        assert_eq!(classify_dir(&t.path().join("app/build")), Some(Kind::GradleBuild));
        assert_eq!(classify_dir(&t.path().join("cs/obj")), Some(Kind::DotnetBuild));
        assert_eq!(classify_dir(&t.path().join("py/__pycache__")), Some(Kind::PythonCache));
        assert_eq!(classify_dir(&t.path().join("tool-cache")), Some(Kind::CacheDirTag));
        // Cargo writes CACHEDIR.TAG into target even when it was moved away from Cargo.toml.
        assert_eq!(classify_dir(&t.path().join("other/target")), Some(Kind::RustTarget));
    }

    #[test]
    fn review_kinds_are_not_regenerable() {
        assert_eq!(Kind::AndroidAvd.safety(), Safety::Review);
        assert_eq!(Kind::UserCache.safety(), Safety::Review);
        assert_eq!(Kind::PipCache.safety(), Safety::Regenerable);
    }

    #[test]
    fn known_caches_keep_the_most_specific_existing_path() {
        let t = TestDir::new();
        let home = t.dir("home");
        let local = t.dir("local");
        t.dir("local/pip/cache/http");
        t.dir("home/.gradle/caches");
        t.dir("home/.cache/pip");
        let places = Places { home: home.clone(), local_data: local.clone(), temp: t.dir("tmp") };
        let found = places.known_caches();
        let paths: Vec<_> = found.iter().map(|(p, _)| p.clone()).collect();
        assert!(paths.contains(&local.join("pip").join("cache")));
        assert!(!paths.contains(&local.join("pip")), "pip parent dropped when pip/cache exists: {paths:?}");
        assert!(paths.contains(&home.join(".gradle").join("caches")));
        assert!(paths.contains(&home.join(".cache").join("pip")));
        assert!(!paths.iter().any(|p| p.ends_with("avd")), "missing folders are skipped");
    }
}
