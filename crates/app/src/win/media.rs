//! Audio playback on Windows with WinRT `Windows.Media.Playback.MediaPlayer` (Windows 10+):
//! remote URLs stream (playback starts once a few seconds are buffered) and local files play
//! from disk. Used by the music plugin (audio only) and WhatsApp voice notes.

use std::path::Path;
use std::sync::{Arc, Mutex};

use windows::Foundation::{TimeSpan, TypedEventHandler, Uri};
use windows::Media::Core::MediaSource;
use windows::Media::Playback::{MediaPlaybackState, MediaPlayer, MediaPlayerFailedEventArgs};
use windows::Storage::StorageFile;
use windows::core::HSTRING;

/// 100 ns ticks.
fn secs(t: TimeSpan) -> f64 {
    t.Duration as f64 / 10_000_000.
}

pub struct Player {
    inner: MediaPlayer,
    failure: Arc<Mutex<Option<String>>>,
    loaded: std::cell::Cell<bool>,
}

impl Player {
    pub fn new(muted: bool) -> windows::core::Result<Self> {
        crate::winpdf::init_apartment();
        let inner = MediaPlayer::new()?;
        inner.SetAutoPlay(false)?;
        inner.SetIsMuted(muted)?;
        let failure = Arc::new(Mutex::new(None));
        let f = failure.clone();
        inner.MediaFailed(&TypedEventHandler::<MediaPlayer, MediaPlayerFailedEventArgs>::new(move |_, args| {
            let msg = args.as_ref().and_then(|a| a.ErrorMessage().ok()).map(|m| m.to_string()).filter(|m| !m.is_empty()).unwrap_or_else(|| "Playback failed".into());
            if let Ok(mut g) = f.lock() {
                *g = Some(msg);
            }
            Ok(())
        }))?;
        Ok(Self { inner, failure, loaded: std::cell::Cell::new(false) })
    }

    fn reset_failure(&self) {
        if let Ok(mut g) = self.failure.lock() {
            *g = None;
        }
    }

    pub fn load_url(&self, url: &str) {
        self.reset_failure();
        let r = Uri::CreateUri(&HSTRING::from(url)).and_then(|u| MediaSource::CreateFromUri(&u)).and_then(|s| self.inner.SetSource(&s));
        self.after_load(r);
    }

    pub fn load_file(&self, path: &Path) {
        self.reset_failure();
        let r = std::path::absolute(path)
            .map_err(|e| windows::core::Error::new(windows::core::HRESULT(-1), e.to_string()))
            .and_then(|abs| StorageFile::GetFileFromPathAsync(&HSTRING::from(abs.as_os_str()))?.get())
            .and_then(|f| MediaSource::CreateFromStorageFile(&f))
            .and_then(|s| self.inner.SetSource(&s));
        self.after_load(r);
    }

    fn after_load(&self, r: windows::core::Result<()>) {
        match r {
            Ok(()) => self.loaded.set(true),
            Err(e) => {
                self.loaded.set(true); // so failure() is reported
                if let Ok(mut g) = self.failure.lock() {
                    *g = Some(e.message().to_string());
                }
            }
        }
    }

    pub fn clear(&self) {
        let _ = self.inner.Pause();
        let _ = self.inner.SetSource(None);
        self.loaded.set(false);
        self.reset_failure();
    }

    pub fn has_item(&self) -> bool {
        self.loaded.get()
    }

    pub fn play(&self) {
        let _ = self.inner.Play();
    }

    pub fn pause(&self) {
        let _ = self.inner.Pause();
    }

    pub fn set_rate(&self, rate: f32) {
        if let Ok(s) = self.inner.PlaybackSession() {
            let _ = s.SetPlaybackRate(rate as f64);
        }
    }

    pub fn set_volume(&self, v: f32) {
        let _ = self.inner.SetVolume(v.clamp(0., 1.) as f64);
    }

    /// AVPlayer-style status: 0 paused / stopped, 1 waiting (opening, buffering), 2 playing.
    pub fn time_control(&self) -> isize {
        match self.inner.PlaybackSession().and_then(|s| s.PlaybackState()) {
            Ok(MediaPlaybackState::Playing) => 2,
            Ok(MediaPlaybackState::Opening) | Ok(MediaPlaybackState::Buffering) => 1,
            _ => 0,
        }
    }

    pub fn is_playing(&self) -> bool {
        self.time_control() == 2
    }

    pub fn time(&self) -> f64 {
        self.inner.PlaybackSession().and_then(|s| s.Position()).map(secs).unwrap_or(0.).max(0.)
    }

    pub fn duration(&self) -> Option<f64> {
        let d = self.inner.PlaybackSession().and_then(|s| s.NaturalDuration()).map(secs).ok()?;
        (d.is_finite() && d > 0.).then_some(d)
    }

    pub fn seek(&self, secs: f64) {
        if let Ok(s) = self.inner.PlaybackSession() {
            let _ = s.SetPosition(TimeSpan { Duration: (secs.max(0.) * 10_000_000.) as i64 });
        }
    }

    pub fn failure(&self) -> Option<String> {
        if !self.loaded.get() {
            return None;
        }
        self.failure.lock().ok()?.clone()
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        let _ = self.inner.Pause();
        let _ = self.inner.Close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 1 s of silence as a 16-bit mono WAV.
    fn silent_wav() -> Vec<u8> {
        let (rate, n) = (8000u32, 8000u32);
        let data = n * 2;
        let mut w = Vec::new();
        w.extend(b"RIFF");
        w.extend((36 + data).to_le_bytes());
        w.extend(b"WAVEfmt ");
        w.extend(16u32.to_le_bytes());
        w.extend(1u16.to_le_bytes());
        w.extend(1u16.to_le_bytes());
        w.extend(rate.to_le_bytes());
        w.extend((rate * 2).to_le_bytes());
        w.extend(2u16.to_le_bytes());
        w.extend(16u16.to_le_bytes());
        w.extend(b"data");
        w.extend(data.to_le_bytes());
        w.extend(vec![0u8; data as usize]);
        w
    }

    #[test]
    fn opens_a_local_file_and_reports_its_duration() {
        let p = std::env::temp_dir().join(format!("jt-media-{}.wav", std::process::id()));
        std::fs::write(&p, silent_wav()).unwrap();
        let player = Player::new(true).unwrap();
        player.load_file(&p);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let d = loop {
            if let Some(d) = player.duration() {
                break Some(d);
            }
            if player.failure().is_some() || std::time::Instant::now() > deadline {
                break None;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        };
        assert!(player.failure().is_none(), "{:?}", player.failure());
        let d = d.expect("duration");
        assert!((d - 1.0).abs() < 0.1, "{d}");
        drop(player);
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn missing_file_is_a_failure() {
        let player = Player::new(true).unwrap();
        player.load_file(Path::new(r"C:\definitely\not\here.mp3"));
        assert!(player.failure().is_some());
    }
}
