//! Non-macOS stand-in for `video_player.rs` (AVPlayerView placed over GPUI). The player is
//! never shown; the asset view and music card fall back to their non-video layouts.
//! TODO Windows: a child HWND with Media Foundation, or decoded frames painted by GPUI.

#![allow(dead_code)]

use gpui::{IntoElement, Styled, div};
use std::path::Path;
use std::rc::Rc;

pub type Id = *mut std::ffi::c_void;

pub const OVERLAY_PLAY: f32 = 40.;
pub const OVERLAY_SKIP: f32 = 30.;
pub const OVERLAY_SKIP_GAP: f32 = 14.;
pub const OVERLAY_BUTTON: f32 = 24.;
pub const OVERLAY_MARGIN: f32 = 6.;
pub const OVERLAY_GAP: f32 = 4.;
pub const OVERLAY_PAD: f32 = 10.;
pub const OVERLAY_BAR_BOTTOM: f32 = 10.;
pub const OVERLAY_VOL_W: f32 = 52.;
pub const OVERLAY_VOL_ICON: f32 = 16.;
pub const OVERLAY_ROW_BOTTOM: f32 = OVERLAY_BAR_BOTTOM + 11.5;

#[derive(Clone, PartialEq)]
pub struct OverlayInfo {
    pub hover: bool,
    pub playing: bool,
    pub title: String,
    pub channel: String,
    pub progress: f32,
    pub time: String,
    pub accent: (f32, f32, f32),
    pub volume: f32,
}

pub struct NativePlayer;

impl NativePlayer {
    pub fn new(_path: &Path, _audio: bool) -> Rc<Self> {
        Rc::new(Self)
    }

    pub fn for_player(_player: Id) -> Rc<Self> {
        Rc::new(Self)
    }

    pub fn set_corner_radius(&self, _r: f64) {}

    pub fn set_overlay(&self, _info: Option<OverlayInfo>) {}

    pub fn shown_in(&self, _window: &gpui::Window) -> bool {
        false
    }

    pub fn is_hidden(&self) -> bool {
        true
    }
}

pub fn player_slot(_player: Rc<NativePlayer>) -> impl IntoElement {
    div().size_full()
}

pub fn frame_end(_suppress: bool) -> impl IntoElement {
    div().absolute().size_0()
}
