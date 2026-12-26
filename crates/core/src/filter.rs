//! Drops recognizer output that is not speech from the video: Whisper-family
//! models invent stock phrases over silence and music, and label non-speech
//! with tags such as `[Music]`.

use serde::Deserialize;

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct FilterConfig {
    /// An utterance consisting of exactly one of these phrases is dropped.
    /// Compared ignoring case, punctuation and spacing.
    pub blocklist: Vec<String>,
    /// How many times in a row the same sentence may appear before further
    /// repeats are dropped as a decoding loop. 0 disables the check.
    pub max_repeats: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rejection {
    Empty,
    Blocklisted,
    Repeated,
}

impl Rejection {
    pub fn reason(self) -> &'static str {
        match self {
            Rejection::Empty => "no speech",
            Rejection::Blocklisted => "known hallucination",
            Rejection::Repeated => "repeated output",
        }
    }
}

pub struct TranscriptFilter {
    blocklist: Vec<String>,
    max_repeats: usize,
    last: String,
    repeats: usize,
}

impl TranscriptFilter {
    pub fn new(cfg: &FilterConfig) -> Self {
        Self {
            blocklist: cfg.blocklist.iter().map(|p| normalize(p)).collect(),
            max_repeats: cfg.max_repeats,
            last: String::new(),
            repeats: 0,
        }
    }

    /// Returns the cleaned text of a final transcript, or why it is dropped.
    pub fn accept(&mut self, text: &str) -> Result<String, Rejection> {
        let cleaned = strip_tags(text);
        let key = normalize(&cleaned);
        if key.is_empty() {
            return Err(Rejection::Empty);
        }
        if self.blocklist.contains(&key) {
            return Err(Rejection::Blocklisted);
        }
        if key == self.last {
            self.repeats += 1;
            if self.max_repeats > 0 && self.repeats > self.max_repeats {
                return Err(Rejection::Repeated);
            }
        } else {
            self.last = key;
            self.repeats = 1;
        }
        Ok(cleaned)
    }
}

/// Removes bracketed annotations (`[Music]`, `(拍手)`, `♪`) and trims.
fn strip_tags(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut closers: Vec<char> = Vec::new();
    for c in text.chars() {
        if let Some(&closer) = closers.last() {
            if c == closer {
                closers.pop();
            }
            continue;
        }
        match c {
            '[' => closers.push(']'),
            '(' => closers.push(')'),
            '（' => closers.push('）'),
            '【' => closers.push('】'),
            '♪' | '♫' => {}
            _ => out.push(c),
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn normalize(text: &str) -> String {
    text.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn filter() -> TranscriptFilter {
        TranscriptFilter::new(&FilterConfig {
            blocklist: vec![
                "Thank you for watching.".into(),
                "ご視聴ありがとうございました".into(),
            ],
            max_repeats: 2,
        })
    }

    #[test]
    fn keeps_normal_speech() {
        assert_eq!(filter().accept("  Hello  there. ").unwrap(), "Hello there.");
    }

    #[test]
    fn drops_tags_and_blank_output() {
        let mut f = filter();
        assert_eq!(f.accept("[Music]"), Err(Rejection::Empty));
        assert_eq!(f.accept("(拍手) ♪"), Err(Rejection::Empty));
        assert_eq!(f.accept(" ... "), Err(Rejection::Empty));
        assert_eq!(f.accept("[Music] So, today").unwrap(), "So, today");
    }

    #[test]
    fn drops_blocklisted_phrases_only_as_whole_utterances() {
        let mut f = filter();
        assert_eq!(
            f.accept("thank you for watching!"),
            Err(Rejection::Blocklisted)
        );
        assert_eq!(
            f.accept("ご視聴ありがとうございました。"),
            Err(Rejection::Blocklisted)
        );
        assert!(
            f.accept("Thank you for watching my last video, by the way.")
                .is_ok()
        );
    }

    #[test]
    fn drops_decoding_loops() {
        let mut f = filter();
        assert!(f.accept("Yes.").is_ok());
        assert!(f.accept("Yes.").is_ok());
        assert_eq!(f.accept("Yes."), Err(Rejection::Repeated));
        assert!(f.accept("No.").is_ok());
        assert!(f.accept("Yes.").is_ok());
    }
}
