use anyhow::Result;

pub struct SttRequest<'a> {
    /// One utterance, mono at [`crate::audio::SAMPLE_RATE`].
    pub audio: &'a [f32],
    /// ISO 639-1 code of the spoken language; `None` lets the engine detect it.
    pub language: Option<&'a str>,
    /// Text that biases decoding towards expected vocabulary. Engines may ignore it.
    pub prompt: Option<&'a str>,
    /// `true` for an interim pass over an utterance that is still being spoken:
    /// the result is replaced shortly, so engines should favour speed.
    pub partial: bool,
}

#[derive(Debug, Clone, Default)]
pub struct SttOutput {
    pub text: String,
    /// Language the engine decoded in, when it knows.
    pub language: Option<String>,
}

/// Speech-to-text engine. One instance serves one pipeline and is called from
/// a single worker thread.
pub trait SttEngine: Send {
    fn transcribe(&mut self, req: &SttRequest<'_>) -> Result<SttOutput>;
}
