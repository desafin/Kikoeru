//! What is on screen: the lines recognized so far and the one being spoken,
//! built up from pipeline events.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use chrono::{DateTime, Local};
use kikoeru_core::event::Event;

/// Lines kept for the history view.
const HISTORY: usize = 500;

#[derive(Debug, Clone)]
pub struct Line {
    pub id: u64,
    pub at: DateTime<Local>,
    pub source: String,
    /// Empty until the translator has produced something.
    pub translation: String,
    /// A translation is coming (or is being streamed into `translation`).
    pub translating: bool,
    /// When the line last changed; subtitles fade some time after this.
    pub updated: Instant,
}

impl Line {
    /// The text a viewer should read: the translation once there is one,
    /// the original for speech that needs none.
    pub fn display(&self) -> &str {
        if !self.translation.is_empty() || self.translating {
            &self.translation
        } else {
            &self.source
        }
    }
}

#[derive(Default)]
pub struct Subtitles {
    lines: VecDeque<Line>,
    /// Interim source text of the utterance being spoken.
    interim: Option<(u64, String)>,
}

impl Subtitles {
    pub fn apply(&mut self, event: &Event, now: Instant) {
        match event {
            Event::Partial { id, text } => self.interim = Some((*id, text.clone())),
            Event::Discarded { id } => self.end_interim(*id),
            Event::Transcript(t) => {
                self.end_interim(t.id);
                self.lines.push_back(Line {
                    id: t.id,
                    at: t.at,
                    source: t.text.clone(),
                    translation: String::new(),
                    translating: t.will_translate,
                    updated: now,
                });
                while self.lines.len() > HISTORY {
                    self.lines.pop_front();
                }
            }
            Event::TranslationDelta { id, text } => {
                if let Some(line) = self.line_mut(*id) {
                    line.translation = text.clone();
                    line.updated = now;
                }
            }
            Event::Translation(t) => {
                if let Some(line) = self.line_mut(t.id) {
                    line.translation = t.text.clone();
                    line.translating = false;
                    line.updated = now;
                }
            }
            Event::Finished => {
                self.interim = None;
                // Translations that will never arrive: fall back to the original.
                for line in &mut self.lines {
                    line.translating = false;
                }
            }
            Event::Error(_) | Event::Level(_) => {}
        }
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// Every line, oldest first.
    pub fn lines(&self) -> impl DoubleEndedIterator<Item = &Line> {
        self.lines.iter()
    }

    pub fn interim(&self) -> Option<&str> {
        self.interim.as_ref().map(|(_, text)| text.as_str())
    }

    /// The lines a subtitle display shows at `now`: the newest `max` that
    /// have something to read and changed within `linger`, oldest first.
    pub fn visible(&self, now: Instant, max: usize, linger: Duration) -> Vec<&Line> {
        let mut recent: Vec<&Line> = self
            .lines
            .iter()
            .rev()
            .take_while(|line| now.duration_since(line.updated) < linger)
            .filter(|line| !line.display().is_empty())
            .take(max)
            .collect();
        recent.reverse();
        recent
    }

    fn end_interim(&mut self, id: u64) {
        if self
            .interim
            .as_ref()
            .is_some_and(|(current, _)| *current == id)
        {
            self.interim = None;
        }
    }

    fn line_mut(&mut self, id: u64) -> Option<&mut Line> {
        self.lines.iter_mut().rev().find(|line| line.id == id)
    }
}

#[cfg(test)]
mod tests {
    use kikoeru_core::event::{Transcript, Translation};

    use super::*;

    fn transcript(id: u64, text: &str, will_translate: bool) -> Event {
        Event::Transcript(Transcript {
            id,
            at: Local::now(),
            start: Duration::ZERO,
            end: Duration::ZERO,
            language: Some("en".into()),
            text: text.into(),
            will_translate,
            stt_time: Duration::ZERO,
        })
    }

    fn translation(id: u64, text: &str) -> Event {
        Event::Translation(Translation {
            id,
            text: text.into(),
            translate_time: Duration::ZERO,
        })
    }

    fn shown(subtitles: &Subtitles, now: Instant) -> Vec<String> {
        subtitles
            .visible(now, 2, Duration::from_secs(8))
            .iter()
            .map(|line| line.display().to_string())
            .collect()
    }

    #[test]
    fn a_line_goes_from_interim_to_source_to_streamed_translation() {
        let now = Instant::now();
        let mut subtitles = Subtitles::default();

        subtitles.apply(
            &Event::Partial {
                id: 1,
                text: "Hel".into(),
            },
            now,
        );
        assert_eq!(subtitles.interim(), Some("Hel"));
        assert!(shown(&subtitles, now).is_empty());

        subtitles.apply(&transcript(1, "Hello.", true), now);
        assert_eq!(subtitles.interim(), None);
        assert!(
            shown(&subtitles, now).is_empty(),
            "nothing to read until translated"
        );

        subtitles.apply(
            &Event::TranslationDelta {
                id: 1,
                text: "안녕".into(),
            },
            now,
        );
        assert_eq!(shown(&subtitles, now), ["안녕"]);
        subtitles.apply(&translation(1, "안녕하세요."), now);
        assert_eq!(shown(&subtitles, now), ["안녕하세요."]);
        assert_eq!(subtitles.lines().next().unwrap().source, "Hello.");
    }

    #[test]
    fn untranslated_speech_shows_its_original() {
        let now = Instant::now();
        let mut subtitles = Subtitles::default();
        subtitles.apply(&transcript(1, "안녕하세요", false), now);
        assert_eq!(shown(&subtitles, now), ["안녕하세요"]);
    }

    #[test]
    fn only_the_newest_fresh_lines_are_visible() {
        let start = Instant::now();
        let mut subtitles = Subtitles::default();
        for (i, at) in [0u64, 1, 2].into_iter().zip([0, 5, 6]) {
            let now = start + Duration::from_secs(at);
            subtitles.apply(&transcript(i, "x", true), now);
            subtitles.apply(&translation(i, &format!("line {i}")), now);
        }
        // At 7 s all three are fresh; the two newest are shown, oldest first.
        assert_eq!(
            shown(&subtitles, start + Duration::from_secs(7)),
            ["line 1", "line 2"]
        );
        // At 13.5 s only the lines from 5 s and 6 s are within 8 s... and at 14.5 s none.
        assert_eq!(
            shown(&subtitles, start + Duration::from_millis(13_500)),
            ["line 2"]
        );
        assert!(shown(&subtitles, start + Duration::from_millis(14_500)).is_empty());
        assert_eq!(subtitles.lines().count(), 3, "history keeps everything");
    }

    #[test]
    fn a_newer_interim_survives_an_older_utterance_ending() {
        let now = Instant::now();
        let mut subtitles = Subtitles::default();
        subtitles.apply(
            &Event::Partial {
                id: 2,
                text: "next".into(),
            },
            now,
        );
        subtitles.apply(&Event::Discarded { id: 1 }, now);
        assert_eq!(subtitles.interim(), Some("next"));
        subtitles.apply(&Event::Discarded { id: 2 }, now);
        assert_eq!(subtitles.interim(), None);
    }

    #[test]
    fn a_missing_translation_falls_back_to_the_original_at_the_end() {
        let now = Instant::now();
        let mut subtitles = Subtitles::default();
        subtitles.apply(&transcript(1, "Hello.", true), now);
        subtitles.apply(&Event::Finished, now);
        assert_eq!(shown(&subtitles, now), ["Hello."]);
    }
}
