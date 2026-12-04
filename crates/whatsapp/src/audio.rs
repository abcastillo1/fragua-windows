//! Audio helpers shared by the app's voice notes and transcription: Ogg/Opus → PCM (libopus,
//! linked statically) and PCM → WAV, so no external converter (ffmpeg) is needed.

use std::io::Cursor;

// Links libopus statically (feature `static`): nothing to install.
use audiopus_sys as _;

/// Opus always decodes at 48 kHz here.
pub const RATE: u32 = 48_000;

/// Decode an Ogg/Opus file to mono/stereo 16-bit PCM at 48 kHz: (samples interleaved, channels).
pub fn decode_ogg_opus(bytes: &[u8]) -> Result<(Vec<i16>, usize), String> {
    let mut reader = ogg::PacketReader::new(Cursor::new(bytes));
    let head = reader.read_packet().map_err(|e| e.to_string())?.ok_or("archivo vacío")?;
    if !head.data.starts_with(b"OpusHead") || head.data.len() < 12 {
        return Err("no es Opus".into());
    }
    let channels = head.data[9].clamp(1, 2) as usize;
    let pre_skip = u16::from_le_bytes([head.data[10], head.data[11]]) as usize;
    let mut decoder = opus::Decoder::new(RATE, if channels == 2 { opus::Channels::Stereo } else { opus::Channels::Mono }).map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    let mut buf = vec![0i16; 5760 * channels];
    while let Some(p) = reader.read_packet().map_err(|e| e.to_string())? {
        if p.data.starts_with(b"OpusTags") {
            continue;
        }
        match decoder.decode(&p.data, &mut buf, false) {
            Ok(n) => out.extend_from_slice(&buf[..n * channels]),
            Err(_) => continue,
        }
    }
    let skip = (pre_skip * channels).min(out.len());
    out.drain(..skip);
    Ok((out, channels))
}

pub fn wav_bytes(pcm: &[i16], channels: usize, rate: u32) -> Vec<u8> {
    let data_len = (pcm.len() * 2) as u32;
    let mut v = Vec::with_capacity(44 + data_len as usize);
    v.extend_from_slice(b"RIFF");
    v.extend_from_slice(&(36 + data_len).to_le_bytes());
    v.extend_from_slice(b"WAVEfmt ");
    v.extend_from_slice(&16u32.to_le_bytes());
    v.extend_from_slice(&1u16.to_le_bytes());
    v.extend_from_slice(&(channels as u16).to_le_bytes());
    v.extend_from_slice(&rate.to_le_bytes());
    v.extend_from_slice(&(rate * channels as u32 * 2).to_le_bytes());
    v.extend_from_slice(&((channels * 2) as u16).to_le_bytes());
    v.extend_from_slice(&16u16.to_le_bytes());
    v.extend_from_slice(b"data");
    v.extend_from_slice(&data_len.to_le_bytes());
    for s in pcm {
        v.extend_from_slice(&s.to_le_bytes());
    }
    v
}

/// What whisper expects: mono, 16 kHz. Opus at 48 kHz is exactly 3× that, so each output
/// sample is the average of three (enough low-pass for speech).
pub fn to_whisper_pcm(pcm: &[i16], channels: usize) -> Vec<i16> {
    let channels = channels.max(1);
    let mono = pcm.chunks_exact(channels).map(|f| (f.iter().map(|&s| s as i32).sum::<i32>() / channels as i32) as i16);
    let mono: Vec<i16> = mono.collect();
    mono.chunks(3).map(|c| (c.iter().map(|&s| s as i32).sum::<i32>() / c.len() as i32) as i16).collect()
}

/// An Ogg/Opus file → a 16 kHz mono WAV, ready for whisper.
pub fn ogg_to_whisper_wav(bytes: &[u8]) -> Result<Vec<u8>, String> {
    let (pcm, ch) = decode_ogg_opus(bytes)?;
    Ok(wav_bytes(&to_whisper_pcm(&pcm, ch), 1, 16_000))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn downmixes_and_resamples_to_16k() {
        // Stereo 48 kHz: 6 frames → 2 mono samples at 16 kHz.
        let pcm = [100, 300, 100, 300, 100, 300, 0, 0, 0, 0, 30, 30];
        assert_eq!(to_whisper_pcm(&pcm, 2), vec![200, 10]);
    }

    #[test]
    fn wav_header_says_what_it_holds() {
        let w = wav_bytes(&[1, 2, 3], 1, 16_000);
        assert_eq!(&w[0..4], b"RIFF");
        assert_eq!(u32::from_le_bytes(w[24..28].try_into().unwrap()), 16_000);
        assert_eq!(w.len(), 44 + 6);
    }

    #[test]
    fn rejects_non_opus() {
        assert!(decode_ogg_opus(b"not an ogg").is_err());
    }
}
