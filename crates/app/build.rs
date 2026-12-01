//! Embeds what the updater needs to know about this build:
//! - FRAGUA_GIT_SHA: the commit it was compiled from (source installs compare it with main).
//! - FRAGUA_SOURCE_DIR: the clone it was compiled from (where a source update pulls and builds).
//! - FRAGUA_RELEASE / FRAGUA_VERSION: set for the DMG built by CI (compared with the latest release).

use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    let root = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("../..").canonicalize().unwrap();
    println!("cargo:rustc-env=FRAGUA_SOURCE_DIR={}", root.display());

    let git = root.join(".git");
    // Rebuild the stamp when HEAD moves (checkout or commit).
    println!("cargo:rerun-if-changed={}", git.join("HEAD").display());
    println!("cargo:rerun-if-changed={}", git.join("packed-refs").display());
    if let Ok(head) = std::fs::read_to_string(git.join("HEAD"))
        && let Some(r) = head.trim().strip_prefix("ref: ")
    {
        println!("cargo:rerun-if-changed={}", git.join(r).display());
    }
    let sha = git_out(&root, &["rev-parse", "HEAD"]).unwrap_or_default();
    println!("cargo:rustc-env=FRAGUA_GIT_SHA={sha}");

    println!("cargo:rerun-if-env-changed=GITHUB_ACTIONS");
    println!("cargo:rerun-if-env-changed=FRAGUA_VERSION");
    let release = std::env::var("GITHUB_ACTIONS").is_ok_and(|v| v == "true");
    println!("cargo:rustc-env=FRAGUA_RELEASE={}", if release { "1" } else { "" });
    let version = std::env::var("FRAGUA_VERSION").unwrap_or_else(|_| std::env::var("CARGO_PKG_VERSION").unwrap());
    println!("cargo:rustc-env=FRAGUA_VERSION={version}");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        windows_resources(&root, &version);
    }
}

/// Windows: app icon (resource 1, which GPUI loads for its windows) built from
/// packaging/icon.png, plus version info so Explorer / Task Manager show "Fragua".
#[cfg(windows)]
fn windows_resources(root: &Path, version: &str) {
    let png = root.join("packaging/icon.png");
    println!("cargo:rerun-if-changed={}", png.display());
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let ico_path = out.join("fragua.ico");
    let src = image::open(&png).expect("packaging/icon.png").to_rgba8();
    let mut dir = ico::IconDir::new(ico::ResourceType::Icon);
    for size in [16u32, 24, 32, 48, 64, 128, 256] {
        let img = image::imageops::resize(&src, size, size, image::imageops::FilterType::Lanczos3);
        let icon = ico::IconImage::from_rgba_data(size, size, img.into_raw());
        dir.add_entry(ico::IconDirEntry::encode(&icon).expect("encode icon"));
    }
    dir.write(std::fs::File::create(&ico_path).expect("write ico")).expect("write ico");

    // FILEVERSION needs four numbers: 0.4.1 → 0,4,1,0.
    let mut nums: Vec<u16> = version.split(['.', '-']).filter_map(|p| p.parse().ok()).take(4).collect();
    nums.resize(4, 0);
    let numeric = nums.iter().map(u16::to_string).collect::<Vec<_>>().join(",");
    let ico_rc = ico_path.display().to_string().replace('\\', "\\\\");
    let rc = format!(
        r#"1 ICON "{ico_rc}"
1 VERSIONINFO
FILEVERSION {numeric}
PRODUCTVERSION {numeric}
FILEOS 0x40004
FILETYPE 0x1
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904B0"
    BEGIN
      VALUE "CompanyName", "Fragua"
      VALUE "FileDescription", "Fragua"
      VALUE "ProductName", "Fragua"
      VALUE "FileVersion", "{version}"
      VALUE "ProductVersion", "{version}"
      VALUE "OriginalFilename", "fragua.exe"
      VALUE "InternalName", "fragua"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x409, 1200
  END
END
"#
    );
    let rc_path = out.join("fragua.rc");
    std::fs::write(&rc_path, rc).expect("write rc");
    embed_resource::compile(&rc_path, embed_resource::NONE).manifest_optional().expect("compile Windows resources");
}

#[cfg(not(windows))]
fn windows_resources(_root: &Path, _version: &str) {
    // Cross-compiling to Windows from another OS: no resource compiler here; the exe works
    // without an icon.
}

fn git_out(dir: &Path, args: &[&str]) -> Option<String> {
    let out = Command::new("git").arg("-C").arg(dir).args(args).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}
