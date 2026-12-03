//! Embeds what the updater needs to know about this build:
//! - FRAGUA_GIT_SHA: the commit it was compiled from (source installs compare it with main).
//! - FRAGUA_SOURCE_DIR: the clone it was compiled from (where a source update pulls and builds).
//! - FRAGUA_RELEASE / FRAGUA_VERSION: set for the DMG built by CI (compared with the latest release).

use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    // Windows: embed the app icon (Explorer, taskbar, window).
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        println!("cargo:rerun-if-changed=fragua.rc");
        println!("cargo:rerun-if-changed=../../packaging/windows/fragua.ico");
        let _ = embed_resource::compile("fragua.rc", embed_resource::NONE);
    }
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
}

fn git_out(dir: &Path, args: &[&str]) -> Option<String> {
    let out = Command::new("git").arg("-C").arg(dir).args(args).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}
