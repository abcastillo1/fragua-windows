//! System + microphone capture with WASAPI (Windows). Each source runs on its own thread,
//! woken by WASAPI's buffer event (no polling), and writes a 16 kHz mono WAV.
//!
//! * System: loopback of the default output device — what the other participants say.
//! * Microphone: the default capture device — you.
//!
//! A device that sends nothing (loopback while nobody speaks, a muted mic) gets silence
//! appended by wall clock, so both tracks stay aligned with each other and with the video.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow};
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
use windows::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_EVENTCALLBACK, AUDCLNT_STREAMFLAGS_LOOPBACK, IAudioCaptureClient, IAudioClient,
    IMMDeviceEnumerator, MMDeviceEnumerator, WAVEFORMATEX, WAVEFORMATEXTENSIBLE, eCapture, eConsole, eRender,
};
use windows::Win32::System::Com::{CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize};
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};

use crate::wav::{Downsampler, RATE, WavWriter};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// What the computer plays (the other participants).
    System,
    /// The default microphone (you).
    Microphone,
}

impl Source {
    pub fn file_name(self) -> &'static str {
        match self {
            Source::System => "system.wav",
            Source::Microphone => "mic.wav",
        }
    }
}

/// Capture in progress. Dropping it without [`Recording::stop`] also stops it.
pub struct Recording {
    stop: Arc<AtomicBool>,
    threads: Vec<(Source, JoinHandle<Result<PathBuf>>)>,
}

/// Start capturing `sources` into `dir` (`system.wav`, `mic.wav`). Fails if a device can't be
/// opened (e.g. no microphone); nothing keeps running then.
pub fn start(dir: &Path, sources: &[Source]) -> Result<Recording> {
    std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    let stop = Arc::new(AtomicBool::new(false));
    let started = Instant::now();
    let mut threads = Vec::new();
    for &source in sources {
        let (ready_tx, ready_rx) = mpsc::channel::<Result<()>>();
        let (stop2, path) = (stop.clone(), dir.join(source.file_name()));
        let handle = std::thread::Builder::new()
            .name(format!("capture-{source:?}"))
            .spawn(move || capture(source, &path, &stop2, started, ready_tx).map(|_| path))
            .context("spawning capture thread")?;
        match ready_rx.recv() {
            Ok(Ok(())) => threads.push((source, handle)),
            failed => {
                // Undo what already started; the failed thread has returned.
                stop.store(true, Ordering::Relaxed);
                for (_, h) in threads {
                    let _ = h.join();
                }
                let _ = handle.join();
                return Err(match failed {
                    Ok(Err(e)) => e,
                    _ => anyhow!("{source:?}: capture thread failed to start"),
                });
            }
        }
    }
    Ok(Recording { stop, threads })
}

impl Recording {
    /// Stop and close the files. One result per source, in the order they were started.
    pub fn stop(mut self) -> Vec<(Source, Result<PathBuf>)> {
        self.stop.store(true, Ordering::Relaxed);
        std::mem::take(&mut self.threads).into_iter().map(|(s, h)| (s, h.join().unwrap_or_else(|_| Err(anyhow!("{s:?}: capture thread panicked"))))).collect()
    }
}

impl Drop for Recording {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        for (_, h) in std::mem::take(&mut self.threads) {
            let _ = h.join();
        }
    }
}

/// COM for this thread, undone on exit.
struct Com;
impl Com {
    fn init() -> Result<Self> {
        // SAFETY: paired with CoUninitialize in Drop, on the same thread.
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok().context("CoInitializeEx")? };
        Ok(Com)
    }
}
impl Drop for Com {
    fn drop(&mut self) {
        // SAFETY: this thread initialized COM in `init`.
        unsafe { CoUninitialize() };
    }
}

struct Event(HANDLE);
impl Drop for Event {
    fn drop(&mut self) {
        // SAFETY: handle from CreateEventW, closed once.
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

/// Sample layout of the device's mix format.
#[derive(Clone, Copy)]
enum Layout {
    F32,
    I16,
    I32,
}

/// WAVE_FORMAT_IEEE_FLOAT, directly or as the SubFormat of WAVE_FORMAT_EXTENSIBLE.
unsafe fn layout(fmt: *const WAVEFORMATEX) -> Result<Layout> {
    const PCM: u16 = 1;
    const FLOAT: u16 = 3;
    const EXTENSIBLE: u16 = 0xFFFE;
    // SAFETY: fmt is the device mix format (valid until CoTaskMemFree).
    let (tag, bits) = unsafe { ((*fmt).wFormatTag, (*fmt).wBitsPerSample) };
    let tag = if tag == EXTENSIBLE {
        // SAFETY: an EXTENSIBLE format is a WAVEFORMATEXTENSIBLE.
        let sub = unsafe { std::ptr::addr_of!((*(fmt as *const WAVEFORMATEXTENSIBLE)).SubFormat).read_unaligned() };
        // KSDATAFORMAT_SUBTYPE_PCM / _IEEE_FLOAT share all but the first field.
        sub.data1 as u16
    } else {
        tag
    };
    match (tag, bits) {
        (FLOAT, 32) => Ok(Layout::F32),
        (PCM, 16) => Ok(Layout::I16),
        (PCM, 32) => Ok(Layout::I32),
        _ => Err(anyhow!("unsupported device format (tag {tag}, {bits} bits)")),
    }
}

fn capture(source: Source, path: &Path, stop: &AtomicBool, started: Instant, ready: mpsc::Sender<Result<()>>) -> Result<()> {
    let setup = || -> Result<(Com, IAudioClient, IAudioCaptureClient, Event, u32, usize, Layout)> {
        let com = Com::init()?;
        // SAFETY: COM calls on this thread's apartment; the mix format is freed after use.
        unsafe {
            let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).context("audio device enumerator")?;
            let device = match source {
                Source::System => devices.GetDefaultAudioEndpoint(eRender, eConsole).context("no audio output device")?,
                Source::Microphone => devices.GetDefaultAudioEndpoint(eCapture, eConsole).context("no microphone")?,
            };
            let client: IAudioClient = device.Activate(CLSCTX_ALL, None).context("activating audio client")?;
            let fmt = client.GetMixFormat().context("device format")?;
            let (rate, channels) = ((*fmt).nSamplesPerSec, (*fmt).nChannels as usize);
            let layout = layout(fmt);
            let mut flags = AUDCLNT_STREAMFLAGS_EVENTCALLBACK;
            if source == Source::System {
                flags |= AUDCLNT_STREAMFLAGS_LOOPBACK;
            }
            // 200 ms shared-mode buffer.
            let init = client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 2_000_000, 0, fmt, None);
            CoTaskMemFree(Some(fmt as *const _));
            let layout = layout?;
            init.context("initializing audio stream")?;
            let event = Event(CreateEventW(None, false, false, None).context("CreateEventW")?);
            client.SetEventHandle(event.0).context("SetEventHandle")?;
            let cap: IAudioCaptureClient = client.GetService().context("capture service")?;
            client.Start().context("starting audio stream")?;
            Ok((com, client, cap, event, rate, channels, layout))
        }
    };
    let (_com, client, cap, event, rate, channels, layout) = match setup() {
        Ok(v) => v,
        Err(e) => {
            let msg = format!("{source:?}: {e:#}");
            let _ = ready.send(Err(anyhow!(msg.clone())));
            return Err(anyhow!(msg));
        }
    };
    let mut wav = match WavWriter::create(path) {
        Ok(w) => w,
        Err(e) => {
            let _ = ready.send(Err(anyhow!("{}: {e}", path.display())));
            return Err(e.into());
        }
    };
    let _ = ready.send(Ok(()));

    let mut down = Downsampler::new(rate);
    let (mut frames_f32, mut out) = (Vec::<f32>::new(), Vec::<i16>::new());
    let result = (|| -> Result<()> {
        while !stop.load(Ordering::Relaxed) {
            // SAFETY: event handle owned above. The timeout also covers a silent loopback
            // device, which never signals.
            let woke = unsafe { WaitForSingleObject(event.0, 100) } == WAIT_OBJECT_0;
            if woke {
                // SAFETY: GetBuffer/ReleaseBuffer pairs on this thread; data read before release.
                unsafe {
                    while cap.GetNextPacketSize()? > 0 {
                        let (mut data, mut n, mut flags) = (std::ptr::null_mut(), 0u32, 0u32);
                        cap.GetBuffer(&mut data, &mut n, &mut flags, None, None)?;
                        let samples = n as usize * channels;
                        frames_f32.clear();
                        if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || data.is_null() {
                            frames_f32.resize(samples, 0.);
                        } else {
                            match layout {
                                Layout::F32 => frames_f32.extend_from_slice(std::slice::from_raw_parts(data as *const f32, samples)),
                                Layout::I16 => frames_f32.extend(std::slice::from_raw_parts(data as *const i16, samples).iter().map(|s| *s as f32 / 32768.)),
                                Layout::I32 => frames_f32.extend(std::slice::from_raw_parts(data as *const i32, samples).iter().map(|s| *s as f32 / 2_147_483_648.)),
                            }
                        }
                        cap.ReleaseBuffer(n)?;
                        out.clear();
                        down.push(&frames_f32, channels, &mut out);
                        wav.write(&out)?;
                    }
                }
            }
            // Keep up with the clock: pad what the device didn't send (beyond 100 ms of slack).
            let due = (started.elapsed().as_secs_f64() * RATE as f64) as u64;
            if due > wav.samples() + RATE as u64 / 10 {
                wav.write_silence(due - wav.samples())?;
            }
        }
        Ok(())
    })();
    // SAFETY: stopping the stream we started.
    unsafe {
        let _ = client.Stop();
    }
    wav.finish()?;
    result
}

/// Seconds of audio in a WAV written by this module.
pub fn duration(path: &Path) -> Result<Duration> {
    let len = std::fs::metadata(path)?.len();
    Ok(Duration::from_secs_f64(len.saturating_sub(44) as f64 / 2. / RATE as f64))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Loopback of the speakers for ~1.5 s (records nothing audible; plays nothing).
    #[test]
    fn system_capture_writes_an_aligned_track() {
        let dir = std::env::temp_dir().join(format!("rec-audio-{}", std::process::id()));
        let rec = match start(&dir, &[Source::System]) {
            Ok(r) => r,
            // CI machines without an audio device.
            Err(e) if format!("{e:#}").contains("no audio output device") => return,
            Err(e) => panic!("{e:#}"),
        };
        std::thread::sleep(Duration::from_millis(1500));
        let results = rec.stop();
        let path = results.into_iter().next().unwrap().1.unwrap();
        let d = duration(&path).unwrap().as_secs_f64();
        // Silence padding keeps it at wall-clock length even if nothing played.
        assert!((1.3..1.8).contains(&d), "{d} s");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Opens the microphone (Windows shows the mic-in-use indicator), so it's opt-in.
    #[test]
    #[ignore = "uses the microphone; run with --ignored"]
    fn microphone_capture_runs() {
        let dir = std::env::temp_dir().join(format!("rec-mic-{}", std::process::id()));
        let rec = start(&dir, &[Source::System, Source::Microphone]).unwrap();
        std::thread::sleep(Duration::from_millis(1000));
        for (s, r) in rec.stop() {
            let d = duration(&r.unwrap()).unwrap().as_secs_f64();
            assert!((0.8..1.3).contains(&d), "{s:?}: {d} s");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
