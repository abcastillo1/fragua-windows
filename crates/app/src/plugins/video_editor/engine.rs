//! The engine video pages import (`/engine/engine.js`, fonts, sfx, the music engine and the Node
//! hook that resolves `/engine/…`). It ships inside the app and is extracted to
//! `<state>/video-engine/` (only the files whose content changed, so mtimes stay put).

use std::path::PathBuf;

macro_rules! files {
    ($($p:literal),* $(,)?) => {
        &[$(($p, include_bytes!(concat!("../../../assets/video-engine/", $p)))),*]
    };
}

const FILES: &[(&str, &[u8])] = files![
    "engine.js", "sound.mjs", "hook.mjs", "resolve.mjs", "fonts/inter.woff2", "fonts/mono.woff2", "sfx/boom.mp3", "sfx/braam.mp3", "sfx/error.mp3", "sfx/glitch.mp3", "sfx/hit.mp3", "sfx/keys.mp3",
    "sfx/reverse.mp3", "sfx/slam.mp3", "sfx/stamp.mp3", "sfx/sub.mp3", "sfx/whip.mp3", "sfx/riser.mp3",
];

pub fn dir() -> PathBuf {
    workspace_state::state_dir().join("video-engine")
}

/// Writes the engine files that are missing or different; returns the folder.
pub fn ensure() -> PathBuf {
    let dir = dir();
    for (rel, bytes) in FILES {
        let path = dir.join(rel);
        if std::fs::read(&path).is_ok_and(|b| b == *bytes) {
            continue;
        }
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(&path, bytes);
    }
    dir
}
