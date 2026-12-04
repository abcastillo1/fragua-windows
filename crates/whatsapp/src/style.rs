//! How I write on WhatsApp, measured from my own messages, so a suggested reply sounds like me:
//! how often I use emojis, exclamation marks, opening question marks, capitals and full stops,
//! how I laugh and greet, how long my messages are. Pure functions; the app reads the messages
//! (DECISIONS.md D27).

use std::collections::HashMap;

/// Fewer messages than this say nothing reliable about a style.
pub const MIN_MESSAGES: usize = 5;

#[derive(Debug, Clone, PartialEq)]
pub struct Style {
    pub messages: usize,
    /// Percent of messages with at least one emoji.
    pub emoji: u32,
    /// Percent with "!".
    pub exclamation: u32,
    /// Of the messages with "?", percent that also open with "¿".
    pub opening_question: u32,
    /// Percent that start with a capital letter (of those that start with a letter).
    pub capital_start: u32,
    /// Percent that end with ".".
    pub full_stop: u32,
    /// Average length in characters.
    pub avg_len: usize,
    /// How I laugh, most used first ("jaja", "jsjs", "xd").
    pub laughs: Vec<String>,
    /// My most used first words.
    pub openers: Vec<String>,
}

fn is_emoji(c: char) -> bool {
    matches!(c as u32, 0x1F300..=0x1FAFF | 0x2600..=0x27BF | 0x1F000..=0x1F2FF | 0x2B50 | 0xFE0F)
}

fn pct(part: usize, whole: usize) -> u32 {
    (part * 100).checked_div(whole).unwrap_or(0) as u32
}

/// A laugh written as a word: "jaja", "jajajja", "jsjs", "jeje", "haha", "xd".
fn laugh(word: &str) -> Option<String> {
    let w: String = word.to_lowercase().chars().filter(|c| c.is_alphabetic()).collect();
    if w == "xd" || w == "xdd" {
        return Some("xd".into());
    }
    let (js, hs) = (w.matches('j').count(), w.matches('h').count());
    if w.len() < 4 || !w.chars().all(|c| matches!(c, 'j' | 'a' | 'e' | 'i' | 's' | 'h')) || (js < 2 && !(w.starts_with('h') && hs >= 2)) {
        return None;
    }
    let kind = if w.contains('s') && !w.contains('a') {
        "jsjs"
    } else if w.starts_with('h') {
        "haha"
    } else if w.contains('e') && !w.contains('a') {
        "jeje"
    } else {
        "jaja"
    };
    (w.matches(['a', 'e', 's', 'i']).count() >= 2).then(|| kind.to_string())
}

fn top(counts: HashMap<String, usize>, n: usize, min: usize) -> Vec<String> {
    let mut v: Vec<(String, usize)> = counts.into_iter().filter(|(_, c)| *c >= min).collect();
    v.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    v.into_iter().take(n).map(|(w, _)| w).collect()
}

/// My style from `texts` (my text messages). `None` with fewer than [`MIN_MESSAGES`].
pub fn measure(texts: &[String]) -> Option<Style> {
    let texts: Vec<&str> = texts.iter().map(|t| t.trim()).filter(|t| !t.is_empty()).collect();
    if texts.len() < MIN_MESSAGES {
        return None;
    }
    let n = texts.len();
    let count = |f: &dyn Fn(&str) -> bool| texts.iter().filter(|t| f(t)).count();
    let questions = count(&|t| t.contains('?'));
    let letter_start: Vec<char> = texts.iter().filter_map(|t| t.chars().next()).filter(|c| c.is_alphabetic()).collect();
    let (mut laughs, mut openers) = (HashMap::new(), HashMap::new());
    for t in &texts {
        for w in t.split_whitespace() {
            if let Some(l) = laugh(w) {
                *laughs.entry(l).or_insert(0) += 1;
            }
        }
        if let Some(first) = t.split_whitespace().next() {
            let w: String = first.to_lowercase().chars().filter(|c| c.is_alphanumeric()).collect();
            if !w.is_empty() && laugh(&w).is_none() {
                *openers.entry(w).or_insert(0) += 1;
            }
        }
    }
    Some(Style {
        messages: n,
        emoji: pct(count(&|t| t.chars().any(is_emoji)), n),
        exclamation: pct(count(&|t| t.contains('!')), n),
        opening_question: pct(count(&|t| t.contains('?') && t.contains('¿')), questions),
        capital_start: pct(letter_start.iter().filter(|c| c.is_uppercase()).count(), letter_start.len()),
        full_stop: pct(count(&|t| t.ends_with('.') && !t.ends_with("..")), n),
        avg_len: texts.iter().map(|t| t.chars().count()).sum::<usize>() / n,
        laughs: top(laughs, 3, 1),
        openers: top(openers, 6, 2),
    })
}

fn often(p: u32) -> &'static str {
    match p {
        0 => "nunca",
        1..=9 => "casi nunca",
        10..=39 => "a veces",
        40..=79 => "seguido",
        _ => "casi siempre",
    }
}

impl Style {
    /// The style as instructions, in Spanish.
    pub fn describe(&self) -> String {
        let mut out = format!("Medido en {} mensajes míos:\n", self.messages);
        out.push_str(&format!("- Emojis: {} ({}% de mis mensajes).{}\n", often(self.emoji), self.emoji, if self.emoji < 10 { " No agregues emojis." } else { "" }));
        out.push_str(&format!("- Signos de exclamación: {} ({}%).{}\n", often(self.exclamation), self.exclamation, if self.exclamation < 10 { " No uses \"!\"." } else { "" }));
        out.push_str(&format!("- Al preguntar abro con \"¿\": {} ({}%).\n", often(self.opening_question), self.opening_question));
        out.push_str(&format!("- Empiezo con mayúscula: {} ({}%).\n", often(self.capital_start), self.capital_start));
        out.push_str(&format!("- Termino con punto: {} ({}%).\n", often(self.full_stop), self.full_stop));
        let len = match self.avg_len {
            0..=25 => "muy cortos",
            26..=60 => "cortos",
            61..=140 => "medianos",
            _ => "largos",
        };
        out.push_str(&format!("- Mis mensajes son {len} ({} caracteres en promedio); si hay que decir varias cosas, mejor varias líneas cortas.\n", self.avg_len));
        if !self.laughs.is_empty() {
            out.push_str(&format!("- Cuando me río escribo: {}.\n", self.laughs.join(", ")));
        }
        if !self.openers.is_empty() {
            out.push_str(&format!("- Palabras con las que suelo empezar: {}.\n", self.openers.join(", ")));
        }
        out
    }
}

/// Up to `n` of my messages worth showing as examples: varied, not too long, no bare links,
/// no repeats.
pub fn samples(texts: &[String], n: usize) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for t in texts {
        let t = t.trim();
        let words = t.split_whitespace().count();
        if t.is_empty() || t.chars().count() > 280 || (words <= 1 && t.contains("://")) || out.iter().any(|o| o.eq_ignore_ascii_case(t)) {
            continue;
        }
        out.push(t.replace('\n', " / "));
        if out.len() >= n {
            break;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn measures_a_plain_style() {
        let st = measure(&s(&["ya te paso", "dale bro", "jajaja si", "cuanto sale?", "ok ya", "mañana te aviso", "dale"])).unwrap();
        assert_eq!((st.emoji, st.exclamation, st.capital_start, st.full_stop, st.opening_question), (0, 0, 0, 0, 0));
        assert_eq!(st.laughs, ["jaja"]);
        assert_eq!(st.openers, ["dale"]);
        let d = st.describe();
        assert!(d.contains("No agregues emojis") && d.contains("No uses \"!\""), "{d}");
    }

    #[test]
    fn measures_a_formal_style() {
        let st = measure(&s(&["Buenos días, ¿cómo está?", "Perfecto, quedo atento.", "Gracias por la información.", "¡Excelente! 👍", "Le confirmo mañana."])).unwrap();
        assert_eq!(st.capital_start, 100);
        assert_eq!(st.opening_question, 100);
        assert!(st.full_stop >= 60 && st.emoji == 20 && st.exclamation == 20, "{st:?}");
        assert!(measure(&s(&["hola", "ok"])).is_none());
    }

    #[test]
    fn laughs_and_samples() {
        assert_eq!(laugh("JAJAJJA"), Some("jaja".into()));
        assert_eq!(laugh("jsjsjs"), Some("jsjs".into()));
        assert_eq!(laugh("XD"), Some("xd".into()));
        assert_eq!(laugh("jaja,"), Some("jaja".into()));
        assert_eq!(laugh("hasta"), None);
        assert_eq!(laugh("hijas"), None);
        assert_eq!(laugh("jeje"), Some("jeje".into()));
        assert_eq!(laugh("ja"), None);
        assert_eq!(samples(&s(&["ok", "OK", "https://x.y", "a\nb"]), 5), ["ok", "a / b"]);
    }
}
