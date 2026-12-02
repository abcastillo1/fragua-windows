//! The meeting note's transcript, in the shape Google Meet's own transcripts use:
//!
//! ```text
//! Roy: mira, Ariel, Paul te va a explicar…
//! Paul Ledesma: Hola, Ariel, ¿cómo estás? Buen día.
//!
//!
//! 00:07:33
//!
//! Paul Ledesma: ¿no? A ver si…
//! ```
//!
//! One line per turn (consecutive segments of the same speaker are joined), no time on each
//! line, and a timestamp on its own line roughly every [`MARKER_EVERY`] seconds. Lines end
//! with a Markdown hard break so the note renders line by line too.

/// Seconds between timestamp lines (Meet prints one every ~70–80 s).
pub const MARKER_EVERY: f64 = 75.;

/// A transcribed stretch of speech.
#[derive(Clone, Debug, PartialEq)]
pub struct Segment {
    /// Seconds from the start of the recording.
    pub start: f64,
    pub speaker: String,
    pub text: String,
}

/// `HH:MM:SS`.
pub fn timestamp(secs: f64) -> String {
    let s = secs.max(0.) as u64;
    format!("{:02}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
}

/// The transcript section. `segments` may come from several tracks: they're ordered by start.
pub fn transcript(segments: &[Segment]) -> String {
    let mut segs: Vec<&Segment> = segments.iter().filter(|s| !s.text.trim().is_empty()).collect();
    segs.sort_by(|a, b| a.start.total_cmp(&b.start));
    let mut out = String::new();
    let mut last_marker = 0.;
    // (speaker, text) of the turn being built.
    let mut turn: Option<(&str, String)> = None;
    let flush = |turn: &mut Option<(&str, String)>, out: &mut String| {
        if let Some((who, text)) = turn.take() {
            out.push_str(&format!("{who}: {text}  \n"));
        }
    };
    for s in segs {
        if s.start - last_marker >= MARKER_EVERY {
            flush(&mut turn, &mut out);
            last_marker = s.start;
            out.push_str(&format!("\n\n{}\n\n", timestamp(s.start)));
        }
        let text = s.text.trim();
        match &mut turn {
            Some((who, acc)) if *who == s.speaker => {
                acc.push(' ');
                acc.push_str(text);
            }
            _ => {
                flush(&mut turn, &mut out);
                turn = Some((&s.speaker, text.to_string()));
            }
        }
    }
    flush(&mut turn, &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seg(start: f64, who: &str, text: &str) -> Segment {
        Segment { start, speaker: who.into(), text: text.into() }
    }

    #[test]
    fn timestamps() {
        assert_eq!(timestamp(453.9), "00:07:33");
        assert_eq!(timestamp(3725.), "01:02:05");
        assert_eq!(timestamp(-1.), "00:00:00");
    }

    #[test]
    fn meet_style_turns_and_markers() {
        let segs = vec![
            // Out of order on purpose: two tracks merged.
            seg(4.0, "Ariel Castillo", "Ecco, buen día."),
            seg(1.0, "Roy", "Ariel,"),
            seg(6.0, "Paul Ledesma", "Hola, Ariel, ¿cómo estás?"),
            seg(9.0, "Paul Ledesma", "Buen día."),
            seg(12.0, "Ariel Castillo", "   "),
            seg(80.0, "Paul Ledesma", "Mira, te comparto la pantalla."),
            seg(85.0, "Ariel Castillo", "Ya,"),
        ];
        let md = transcript(&segs);
        assert_eq!(
            md,
            "Roy: Ariel,  \n\
             Ariel Castillo: Ecco, buen día.  \n\
             Paul Ledesma: Hola, Ariel, ¿cómo estás? Buen día.  \n\
             \n\n00:01:20\n\n\
             Paul Ledesma: Mira, te comparto la pantalla.  \n\
             Ariel Castillo: Ya,  \n"
        );
    }

    #[test]
    fn a_long_turn_is_split_at_the_marker() {
        let segs = vec![seg(0.0, "Paul", "uno"), seg(70.0, "Paul", "dos"), seg(76.0, "Paul", "tres")];
        assert_eq!(transcript(&segs), "Paul: uno dos  \n\n\n00:01:16\n\nPaul: tres  \n");
    }
}
