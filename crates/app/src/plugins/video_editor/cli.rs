//! `juan-terminal --video-still <folder> [--page p.html] [--into dir] [--numbered] <t>…`: PNG frames
//! of a video part, so a Claude terminal can look at what it edits (the editor never renders the mp4 for it).

use std::path::PathBuf;
use std::sync::atomic::AtomicBool;

use super::{engine, model, render, server::FileServer, tools::Tools};

pub fn still(args: &[String]) -> Result<(), String> {
    let mut folder: Option<PathBuf> = None;
    let (mut page, mut into, mut numbered) = (None, None, false);
    let mut times: Vec<f64> = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--page" => page = it.next().cloned(),
            "--into" => into = it.next().map(PathBuf::from),
            "--numbered" => numbered = true,
            v if folder.is_none() => folder = Some(PathBuf::from(v)),
            v => times.push(v.parse().map_err(|_| format!("tiempo inválido: {v}"))?),
        }
    }
    let folder = folder.ok_or("uso: --video-still <carpeta> [--page p.html] [--into dir] <t>…")?;
    let folder = std::fs::canonicalize(&folder).map_err(|e| format!("{}: {e}", folder.display()))?;
    if times.is_empty() {
        return Err("falta al menos un tiempo (segundos)".into());
    }
    let root = folder.ancestors().find_map(model::root_at).ok_or("la carpeta no está dentro de una raíz de videos (video-studio.json)")?;
    let engine_dir = engine::ensure();
    let tools = Tools::locate();
    let tl = model::timelines(&tools, &engine_dir, std::slice::from_ref(&folder)).remove(&folder).unwrap_or_default();
    if let Some(e) = tl.error {
        return Err(e);
    }
    let outs = tl.outputs();
    let out = outs.iter().find(|o| Some(&o.page) == page.as_ref()).or(outs.first()).ok_or("el timeline no exporta NAME ni OUTPUTS")?;
    let part = render::Part { dir: folder.clone(), page: out.page.clone(), name: out.name.clone(), size: out.size, fps: tl.fps.unwrap_or(60.), duration: tl.duration.unwrap_or(0.) };
    let server = FileServer::start(root.path.clone(), engine_dir.clone(), tools.clone()).map_err(|e| e.to_string())?;
    let cancel = AtomicBool::new(false);
    let ctx = render::Ctx { server: &server, root: &root.path, engine: &engine_dir, tools: &tools, cancel: &cancel };
    let into = into.unwrap_or_else(|| folder.join("out/stills"));
    let files = render::stills(&ctx, &part, &times, &into, numbered)?;
    for f in files {
        println!("{}", f.display());
    }
    Ok(())
}

/// `--video-library <folder>`: lists the videos of the roots around a folder (diagnostics).
pub fn library(args: &[String]) -> Result<(), String> {
    let base = std::fs::canonicalize(args.first().ok_or("uso: --video-library <carpeta>")?).map_err(|e| e.to_string())?;
    let (engine_dir, tools) = (engine::ensure(), Tools::locate());
    println!("faltan: {:?}", tools.missing());
    for root in model::roots_in(&base) {
        println!("raíz {} · {}", root.name, root.path.display());
        for v in model::library(&root, &tools, &engine_dir) {
            println!("  {} studio={} partes={} {:.1}s {:?} stale={} final={:?}", v.name, v.studio, v.parts, v.duration, v.size, v.stale, v.final_file);
            if v.studio {
                if let Ok(p) = model::project(&root, &v.name, &tools, &engine_dir) {
                    for part in p.parts {
                        println!("    {} · {:.1}s {:?} lines={} hits={} stale={} {:?}", part.name, part.duration, part.size, part.lines.len(), part.hits.len(), part.stale, part.changed);
                    }
                }
            }
        }
    }
    Ok(())
}
