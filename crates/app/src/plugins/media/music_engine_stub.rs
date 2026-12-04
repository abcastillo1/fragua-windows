//! Windows: no native audio/video engine wired up yet. Same API as `music_engine.rs`; the
//! player never loads anything (the media plugin says it isn't available).
#![allow(dead_code)]

use std::path::Path;

use futures::channel::mpsc::UnboundedSender;

pub type Id = *mut std::ffi::c_void;

pub struct AvPlayer;

impl AvPlayer {
    pub fn new(_muted: bool) -> Self {
        Self
    }
    pub fn raw(&self) -> Id {
        std::ptr::null_mut()
    }
    pub fn load(&self, _url: &str) {}
    pub fn load_file(&self, _path: &Path) {}
    pub fn clear(&self) {}
    pub fn has_item(&self) -> bool {
        false
    }
    pub fn play(&self) {}
    pub fn play_now(&self) {}
    pub fn set_rate(&self, _rate: f32) {}
    pub fn set_volume(&self, _v: f32) {}
    pub fn pause(&self) {}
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
        Some("La reproducción aún no está disponible en Windows.".into())
    }
}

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
