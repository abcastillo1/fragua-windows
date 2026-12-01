//! Windows version of `music_engine.rs`: playback with WinRT MediaPlayer (see `win/media.rs`),
//! audio only. Now Playing / media keys (SystemMediaTransportControls) and the menu bar mini
//! player are no-ops for now.

#![allow(dead_code)]

use std::path::Path;

use futures::channel::mpsc::UnboundedSender;

type Id = *mut std::ffi::c_void;

/// One player for the whole session (audio; video isn't shown on Windows yet).
pub struct AvPlayer {
    p: Option<crate::winmedia::Player>,
}

impl AvPlayer {
    pub fn new(muted: bool) -> Self {
        Self { p: crate::winmedia::Player::new(muted).ok() }
    }

    pub fn raw(&self) -> Id {
        std::ptr::null_mut()
    }

    pub fn load(&self, url: &str) {
        if let Some(p) = &self.p {
            p.load_url(url);
        }
    }

    pub fn load_file(&self, path: &Path) {
        if let Some(p) = &self.p {
            p.load_file(path);
        }
    }

    pub fn clear(&self) {
        if let Some(p) = &self.p {
            p.clear();
        }
    }

    pub fn has_item(&self) -> bool {
        self.p.as_ref().is_some_and(|p| p.has_item())
    }

    pub fn play(&self) {
        if let Some(p) = &self.p {
            p.play();
        }
    }

    /// Start right away (AVPlayer's playImmediatelyAtRate); MediaPlayer already does.
    pub fn play_now(&self) {
        self.play();
    }

    pub fn set_rate(&self, rate: f32) {
        if let Some(p) = &self.p {
            p.set_rate(rate);
        }
    }

    pub fn set_volume(&self, v: f32) {
        if let Some(p) = &self.p {
            p.set_volume(v);
        }
    }

    pub fn pause(&self) {
        if let Some(p) = &self.p {
            p.pause();
        }
    }

    /// AVPlayerTimeControlStatus: 0 paused, 1 waiting, 2 playing.
    pub fn time_control(&self) -> isize {
        self.p.as_ref().map_or(0, |p| p.time_control())
    }

    pub fn time(&self) -> f64 {
        self.p.as_ref().map_or(0., |p| p.time())
    }

    pub fn duration(&self) -> Option<f64> {
        self.p.as_ref()?.duration()
    }

    pub fn seek(&self, secs: f64) {
        if let Some(p) = &self.p {
            p.seek(secs);
        }
    }

    pub fn failure(&self) -> Option<String> {
        match &self.p {
            Some(p) => p.failure(),
            None => Some("Windows media playback is unavailable".into()),
        }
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
