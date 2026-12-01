//! Non-macOS stand-in for `music_engine.rs` (AVPlayer, Now Playing, media keys, menu bar mini
//! player). The player never loads anything and reports a clear failure, so the music UI
//! shows an error instead of spinning. TODO Windows: Media Foundation / WinRT MediaPlayer.

#![allow(dead_code)]

use std::path::Path;

use futures::channel::mpsc::UnboundedSender;

type Id = *mut std::ffi::c_void;

const UNSUPPORTED: &str = "Playback is not available on this OS yet.";

pub struct AvPlayer {
    loaded: std::cell::Cell<bool>,
}

impl AvPlayer {
    pub fn new(_muted: bool) -> Self {
        Self { loaded: std::cell::Cell::new(false) }
    }

    pub fn raw(&self) -> Id {
        std::ptr::null_mut()
    }

    pub fn load(&self, _url: &str) {
        self.loaded.set(true);
    }

    pub fn load_file(&self, _path: &Path) {
        self.loaded.set(true);
    }

    pub fn clear(&self) {
        self.loaded.set(false);
    }

    pub fn has_item(&self) -> bool {
        self.loaded.get()
    }

    pub fn play(&self) {}

    pub fn play_now(&self) {}

    pub fn set_rate(&self, _rate: f32) {}

    pub fn set_volume(&self, _v: f32) {}

    pub fn pause(&self) {}

    /// AVPlayerTimeControlStatusPaused.
    pub fn time_control(&self) -> isize {
        0
    }

    pub fn time(&self) -> f64 {
        0.
    }

    pub fn duration(&self) -> Option<f64> {
        None
    }

    pub fn seek(&self, _secs: f64) {}

    pub fn failure(&self) -> Option<String> {
        self.loaded.get().then(|| UNSUPPORTED.to_string())
    }
}

/// Media keys (⏯ ⏮ ⏭), headphones, Control Center and the menu bar Now Playing widget.
#[derive(Clone, Copy, Debug)]
pub enum Remote {
    Toggle,
    Play,
    Pause,
    Next,
    Previous,
    SkipForward,
    SkipBackward,
    Seek(f64),
}

pub fn install_remote_commands(_tx: UnboundedSender<Remote>) {}

pub struct NowPlaying<'a> {
    pub title: &'a str,
    pub artist: &'a str,
    pub duration: f64,
    pub elapsed: f64,
    pub playing: bool,
    pub artwork: Option<&'a Path>,
}

pub fn set_now_playing(_info: Option<NowPlaying>) {}

#[derive(Clone, Copy, Debug)]
pub enum MenuCommand {
    Remote(Remote),
    OpenSearch,
    Stop,
    Rate(bool),
    Volume(f32),
}

pub struct StatusInfo<'a> {
    pub title: &'a str,
    pub artist: &'a str,
    pub playing: bool,
    pub elapsed: f64,
    pub duration: f64,
    pub artwork: Option<&'a Path>,
    pub rating: Option<bool>,
    pub accent: u32,
    pub volume: f32,
}

pub fn volume_symbol(v: f32) -> &'static str {
    if v <= 0.001 {
        "speaker.slash.fill"
    } else if v < 0.34 {
        "speaker.wave.1.fill"
    } else if v < 0.67 {
        "speaker.wave.2.fill"
    } else {
        "speaker.wave.3.fill"
    }
}

pub fn install_status_item(_tx: UnboundedSender<MenuCommand>) {}

pub fn set_status_item(_info: Option<StatusInfo>) {}
