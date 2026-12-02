//! 16 kHz mono 16-bit PCM WAV: the format every recorded track is stored in.

use std::fs::File;
use std::io::{self, BufWriter, Seek, SeekFrom, Write};
use std::path::Path;

pub const RATE: u32 = 16_000;

/// Streams samples to a WAV file; the header's sizes are fixed up by [`WavWriter::finish`]
/// (a file cut short by a crash still plays: most readers ignore the zero sizes).
pub struct WavWriter {
    out: BufWriter<File>,
    samples: u64,
}

impl WavWriter {
    pub fn create(path: &Path) -> io::Result<Self> {
        let mut out = BufWriter::new(File::create(path)?);
        out.write_all(&header(0))?;
        Ok(Self { out, samples: 0 })
    }

    pub fn write(&mut self, samples: &[i16]) -> io::Result<()> {
        for s in samples {
            self.out.write_all(&s.to_le_bytes())?;
        }
        self.samples += samples.len() as u64;
        Ok(())
    }

    /// Append silence (keeps a track aligned with the clock while its device sends nothing).
    pub fn write_silence(&mut self, n: u64) -> io::Result<()> {
        const ZEROS: [u8; 4096] = [0; 4096];
        let mut left = n * 2;
        while left > 0 {
            let k = left.min(ZEROS.len() as u64) as usize;
            self.out.write_all(&ZEROS[..k])?;
            left -= k as u64;
        }
        self.samples += n;
        Ok(())
    }

    pub fn samples(&self) -> u64 {
        self.samples
    }

    pub fn finish(mut self) -> io::Result<u64> {
        self.out.flush()?;
        let mut f = self.out.into_inner().map_err(|e| e.into_error())?;
        f.seek(SeekFrom::Start(0))?;
        f.write_all(&header(self.samples))?;
        f.sync_all()?;
        Ok(self.samples)
    }
}

fn header(samples: u64) -> [u8; 44] {
    let data = (samples * 2).min(u32::MAX as u64 - 36) as u32;
    let mut h = [0u8; 44];
    h[0..4].copy_from_slice(b"RIFF");
    h[4..8].copy_from_slice(&(36 + data).to_le_bytes());
    h[8..16].copy_from_slice(b"WAVEfmt ");
    h[16..20].copy_from_slice(&16u32.to_le_bytes());
    h[20..22].copy_from_slice(&1u16.to_le_bytes()); // PCM
    h[22..24].copy_from_slice(&1u16.to_le_bytes()); // mono
    h[24..28].copy_from_slice(&RATE.to_le_bytes());
    h[28..32].copy_from_slice(&(RATE * 2).to_le_bytes());
    h[32..34].copy_from_slice(&2u16.to_le_bytes());
    h[34..36].copy_from_slice(&16u16.to_le_bytes());
    h[36..40].copy_from_slice(b"data");
    h[40..44].copy_from_slice(&data.to_le_bytes());
    h
}

/// Device frames (any rate, any channel count, f32 in −1…1) → 16 kHz mono i16. Each output
/// sample is the average of the input frames it covers, which also low-passes enough for
/// speech; the fractional position carries across calls, so packet sizes don't matter.
pub struct Downsampler {
    step: f64,
    pos: f64,
    sum: f64,
    n: u32,
}

impl Downsampler {
    pub fn new(in_rate: u32) -> Self {
        Self { step: in_rate as f64 / RATE as f64, pos: 0., sum: 0., n: 0 }
    }

    /// `frames`: interleaved samples, `channels` per frame. Appends to `out`.
    pub fn push(&mut self, frames: &[f32], channels: usize, out: &mut Vec<i16>) {
        let channels = channels.max(1);
        for frame in frames.chunks_exact(channels) {
            let mono = frame.iter().sum::<f32>() / channels as f32;
            self.sum += mono as f64;
            self.n += 1;
            self.pos += 1.;
            if self.pos >= self.step {
                self.pos -= self.step;
                let v = (self.sum / self.n as f64).clamp(-1., 1.);
                out.push((v * i16::MAX as f64) as i16);
                self.sum = 0.;
                self.n = 0;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_a_valid_header_after_finish() {
        let p = std::env::temp_dir().join(format!("rec-wav-{}.wav", std::process::id()));
        let mut w = WavWriter::create(&p).unwrap();
        w.write(&[1, -1, 2]).unwrap();
        w.write_silence(5000).unwrap();
        assert_eq!(w.finish().unwrap(), 5003);
        let b = std::fs::read(&p).unwrap();
        assert_eq!(&b[0..4], b"RIFF");
        assert_eq!(u32::from_le_bytes(b[24..28].try_into().unwrap()), RATE);
        assert_eq!(u32::from_le_bytes(b[40..44].try_into().unwrap()), 5003 * 2);
        assert_eq!(b.len(), 44 + 5003 * 2);
        assert_eq!(i16::from_le_bytes([b[46], b[47]]), -1);
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn downsamples_48k_stereo_to_16k_mono() {
        let mut d = Downsampler::new(48_000);
        let mut out = Vec::new();
        // 1 s of stereo at 48 kHz, fed in odd-sized packets: left 0.5, right -0.1.
        let frame = [0.5f32, -0.1];
        let one_sec: Vec<f32> = frame.iter().copied().cycle().take(48_000 * 2).collect();
        for chunk in one_sec.chunks(2 * 441) {
            d.push(chunk, 2, &mut out);
        }
        assert_eq!(out.len(), 16_000);
        let expect = (0.2 * i16::MAX as f64) as i16;
        assert!(out.iter().all(|s| (s - expect).abs() <= 1), "{}", out[0]);
    }

    #[test]
    fn odd_rates_keep_the_length() {
        let mut d = Downsampler::new(44_100);
        let mut out = Vec::new();
        d.push(&vec![0.0f32; 44_100 * 3], 1, &mut out);
        assert!((out.len() as i64 - 48_000).abs() <= 1, "{}", out.len());
    }
}
