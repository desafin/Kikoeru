use std::time::Duration;

use chrono::{DateTime, Local};

/// Everything the pipeline reports. Front ends (console, overlay, log file)
/// consume a stream of these and never talk to engines directly.
#[derive(Debug, Clone)]
pub enum Event {
    /// Loudest sample (0..=1) of the audio captured since the last one, a few
    /// times a second: shows whether the chosen source carries sound at all.
    Level(f32),
    /// A recoverable failure; the pipeline keeps running.
    Error(String),
    /// Interim source-language text of the utterance being spoken.
    Partial { id: u64, text: String },
    /// An utterance with interim text turned out not to be speech.
    Discarded { id: u64 },
    /// Final source-language text of an utterance.
    Transcript(Transcript),
    /// The translation of utterance `id` as generated so far.
    TranslationDelta { id: u64, text: String },
    /// Final translation of an utterance.
    Translation(Translation),
    /// The audio stream ended and everything in flight has been processed.
    Finished,
}

#[derive(Debug, Clone)]
pub struct Transcript {
    pub id: u64,
    /// Wall-clock time the utterance started.
    pub at: DateTime<Local>,
    /// Offsets into the audio stream.
    pub start: Duration,
    pub end: Duration,
    pub language: Option<String>,
    pub text: String,
    /// Whether a `Translation` with the same id will follow.
    pub will_translate: bool,
    /// Time the recognizer took.
    pub stt_time: Duration,
}

#[derive(Debug, Clone)]
pub struct Translation {
    pub id: u64,
    pub text: String,
    /// Time the translator took.
    pub translate_time: Duration,
}
