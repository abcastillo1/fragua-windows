//! Meeting recording, UI-agnostic (see docs/meeting-recorder-plan.md).
//!
//! * [`wav`]: 16 kHz mono 16-bit WAV writing and the downmix / resampling to it. That's what
//!   whisper wants and plenty for speech, so temporary audio stays small (~115 MB per hour per
//!   track).
//! * [`audio`] (Windows): capture of the system output (loopback: the other participants) and
//!   the microphone (you) into two WAV files that stay aligned in time.
//! * [`note`]: the transcript in Google Meet's layout (`Name: text`, a timestamp line every
//!   ~75 s).

pub mod note;
pub mod wav;

#[cfg(windows)]
pub mod audio;
