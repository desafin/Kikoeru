//! The realtime pipeline: capture → segment → recognize → translate.
//!
//! Each slow stage runs on its own thread and hands work to the next through a
//! queue, so a slow translator never stalls recognition and neither ever
//! blocks capture. Results leave as [`Event`]s.

use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::Instant;

use anyhow::Result;
use chrono::{DateTime, Local};
use crossbeam_channel::{Receiver, Sender, unbounded};

use crate::audio::{AudioSource, SAMPLE_RATE, Stopper};
use crate::config::Config;
use crate::event::{Event, Transcript, Translation};
use crate::filter::{FilterConfig, TranscriptFilter};
use crate::registry::{BuildContext, Registry};
use crate::segmenter::{Segment, Segmenter, SegmenterConfig};
use crate::stt::{SttEngine, SttRequest};
use crate::translate::{Exchange, GlossaryEntry, TranslateRequest, Translator};
use crate::vad::Vad;

/// Engine-independent behaviour of a pipeline, taken from the active profile.
#[derive(Debug, Clone)]
pub struct Settings {
    pub segmenter: SegmenterConfig,
    /// `None`: detected per utterance by the recognizer.
    pub source_language: Option<String>,
    pub target_language: String,
    pub context_sentences: usize,
    pub glossary: Vec<GlossaryEntry>,
    pub filter: FilterConfig,
}

/// The engines of one pipeline, ready to run.
pub struct Parts {
    pub source: Box<dyn AudioSource>,
    pub vad: Box<dyn Vad>,
    pub stt: Box<dyn SttEngine>,
    /// Without a translator the pipeline only transcribes.
    pub translator: Option<Box<dyn Translator>>,
    pub settings: Settings,
}

impl Parts {
    /// Builds the engines a profile names. This is the slow part of starting
    /// up (downloads, model loading); progress goes to `ctx.status`.
    pub fn build(
        config: &Config,
        profile: &str,
        registry: &Registry,
        ctx: &BuildContext<'_>,
    ) -> Result<Self> {
        let resolved = config.resolve(profile)?;
        let vad = registry.vad.build(&config.vad, ctx)?;
        let stt = registry.stt.build(resolved.stt, ctx)?;
        let translator = resolved
            .translator
            .map(|spec| registry.translator.build(spec, ctx))
            .transpose()?;
        // Opened last, so no audio piles up while models load.
        let source = registry.audio.build(&config.audio, ctx)?;
        Ok(Self {
            source,
            vad,
            stt,
            translator,
            settings: Settings {
                segmenter: resolved.profile.segmenter.clone(),
                source_language: config.source_language().map(str::to_string),
                target_language: config.target_language.clone(),
                context_sentences: resolved.profile.context_sentences,
                glossary: config.glossary(),
                filter: config.filter.clone(),
            },
        })
    }
}

/// A running pipeline.
pub struct Pipeline {
    events: Receiver<Event>,
    stopper: Stopper,
    cancelled: Arc<AtomicBool>,
    workers: Vec<JoinHandle<()>>,
}

struct TranslateJob {
    id: u64,
    text: String,
    language: Option<String>,
}

impl Pipeline {
    pub fn start(parts: Parts) -> Self {
        let Parts {
            source,
            vad,
            stt,
            translator,
            settings,
        } = parts;
        let settings = Arc::new(settings);
        let cancelled = Arc::new(AtomicBool::new(false));
        let stopper = source.stopper();
        let started = Local::now();

        let (event_tx, events) = unbounded::<Event>();
        let (segment_tx, segment_rx) = unbounded::<Segment>();
        let (job_tx, job_rx) = unbounded::<TranslateJob>();
        let mut workers = Vec::new();

        workers.push(spawn("capture", {
            let events = event_tx.clone();
            let cfg = settings.segmenter.clone();
            move || capture(source, vad, cfg, segment_tx, events)
        }));

        let translating = translator.is_some();
        workers.push(spawn("recognize", {
            let events = event_tx.clone();
            let settings = settings.clone();
            let cancelled = cancelled.clone();
            let job_tx = translating.then_some(job_tx);
            move || {
                recognize(
                    stt, segment_rx, job_tx, &events, &settings, started, &cancelled,
                );
                if !translating {
                    let _ = events.send(Event::Finished);
                }
            }
        }));

        if let Some(translator) = translator {
            workers.push(spawn("translate", {
                let cancelled = cancelled.clone();
                move || {
                    translate(translator, job_rx, &event_tx, &settings, &cancelled);
                    let _ = event_tx.send(Event::Finished);
                }
            }));
        }

        Self {
            events,
            stopper,
            cancelled,
            workers,
        }
    }

    /// Events in the order they happen. The channel disconnects once the
    /// pipeline has shut down, after [`Event::Finished`].
    pub fn events(&self) -> &Receiver<Event> {
        &self.events
    }

    /// Ends capture and abandons work that has not started yet.
    pub fn stop(&self) {
        self.stopper().stop();
    }

    /// A handle that does what [`Pipeline::stop`] does, for signal handlers
    /// and other threads.
    pub fn stopper(&self) -> Stopper {
        let cancelled = self.cancelled.clone();
        let source = self.stopper.clone();
        Stopper::new(move || {
            cancelled.store(true, Ordering::Relaxed);
            source.stop();
        })
    }

    /// Waits for the workers, which exit once the audio stream has ended and
    /// queued work is done. Engines are released by then.
    pub fn join(self) {
        for worker in self.workers {
            let _ = worker.join();
        }
    }
}

fn spawn(name: &str, body: impl FnOnce() + Send + 'static) -> JoinHandle<()> {
    std::thread::Builder::new()
        .name(format!("kikoeru-{name}"))
        .spawn(body)
        .expect("cannot spawn pipeline thread")
}

fn capture(
    mut source: Box<dyn AudioSource>,
    vad: Box<dyn Vad>,
    cfg: SegmenterConfig,
    segments: Sender<Segment>,
    events: Sender<Event>,
) {
    let mut segmenter = Segmenter::new(vad, cfg);
    let mut buf = vec![0.0f32; SAMPLE_RATE as usize / 10];
    let mut out = Vec::new();
    loop {
        let step = match source.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                let peak = buf[..n].iter().fold(0.0f32, |peak, s| peak.max(s.abs()));
                let _ = events.send(Event::Level(peak.min(1.0)));
                segmenter
                    .push(&buf[..n], &mut out)
                    .map_err(|e| e.context("voice detection"))
            }
            Err(e) => Err(e.context("audio capture")),
        };
        if let Err(e) = step {
            let _ = events.send(Event::Error(format!("{e:#}")));
            break;
        }
        for segment in out.drain(..) {
            if segments.send(segment).is_err() {
                return;
            }
        }
    }
    segmenter.flush(&mut out);
    for segment in out {
        let _ = segments.send(segment);
    }
}

fn recognize(
    mut stt: Box<dyn SttEngine>,
    segments: Receiver<Segment>,
    jobs: Option<Sender<TranslateJob>>,
    events: &Sender<Event>,
    settings: &Settings,
    started: DateTime<Local>,
    cancelled: &AtomicBool,
) {
    let mut filter = TranscriptFilter::new(&settings.filter);
    let mut languages = LanguageTracker::default();
    // Biases the recognizer towards the spelling of terms the user cares about.
    let prompt = (!settings.glossary.is_empty()).then(|| {
        settings
            .glossary
            .iter()
            .map(|g| g.source.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    });

    while let Ok(mut segment) = segments.recv() {
        // An interim snapshot is stale as soon as anything newer is queued.
        while matches!(segment, Segment::Partial { .. }) {
            match segments.try_recv() {
                Ok(newer) => segment = newer,
                Err(_) => break,
            }
        }
        if cancelled.load(Ordering::Relaxed) {
            continue;
        }

        // A fixed language if configured; otherwise short clips, which are too
        // little to identify a language from, borrow the stream's recent one.
        let seconds = match &segment {
            Segment::Partial { audio, .. } | Segment::Final { audio, .. } => {
                audio.len() as f32 / SAMPLE_RATE as f32
            }
            Segment::Cancelled { .. } => 0.0,
        };
        let language = settings
            .source_language
            .clone()
            .or_else(|| languages.hint(seconds).map(str::to_string));
        let detecting = language.is_none();
        let request = |audio, partial| SttRequest {
            audio,
            language: language.as_deref(),
            prompt: prompt.as_deref(),
            partial,
        };
        match segment {
            Segment::Cancelled { id } => {
                let _ = events.send(Event::Discarded { id });
            }
            Segment::Partial { id, audio } => match stt.transcribe(&request(&audio, true)) {
                Ok(output) => {
                    let text = output.text.trim();
                    if !text.is_empty() {
                        let _ = events.send(Event::Partial {
                            id,
                            text: text.to_string(),
                        });
                    }
                }
                Err(e) => {
                    let _ = events.send(Event::Error(format!("speech recognition: {e:#}")));
                }
            },
            Segment::Final {
                id,
                start,
                end,
                audio,
            } => {
                let clock = Instant::now();
                let output = match stt.transcribe(&request(&audio, false)) {
                    Ok(output) => output,
                    Err(e) => {
                        let _ = events.send(Event::Error(format!("speech recognition: {e:#}")));
                        let _ = events.send(Event::Discarded { id });
                        continue;
                    }
                };
                let Ok(text) = filter.accept(&output.text) else {
                    let _ = events.send(Event::Discarded { id });
                    continue;
                };
                if detecting && let Some(detected) = &output.language {
                    languages.observe(detected, seconds);
                }
                let language = output.language.or(language);
                let already_target = language.as_deref() == Some(&settings.target_language);
                let will_translate = jobs.is_some() && !already_target;
                let _ = events.send(Event::Transcript(Transcript {
                    id,
                    at: started + start,
                    start,
                    end,
                    language: language.clone(),
                    text: text.clone(),
                    will_translate,
                    stt_time: clock.elapsed(),
                }));
                if let (true, Some(jobs)) = (will_translate, &jobs) {
                    let _ = jobs.send(TranslateJob { id, text, language });
                }
            }
        }
    }
}

/// Remembers which languages the stream was recently detected in.
///
/// Language identification needs a few seconds of speech; on a short
/// interjection it guesses, and a wrong guess yields text in the wrong
/// language. So short utterances are decoded in the language the stream has
/// clearly been in lately, while longer ones are always identified afresh,
/// which is how a change of language is noticed.
#[derive(Default)]
struct LanguageTracker {
    /// Language and length in seconds of recent freely identified utterances.
    recent: VecDeque<(String, f32)>,
}

impl LanguageTracker {
    /// Utterances shorter than this borrow the recent language.
    const SHORT_SECS: f32 = 4.0;
    /// Seconds of identified speech needed before trusting the history.
    const MIN_EVIDENCE_SECS: f32 = 6.0;
    /// Share of recent speech one language needs to count as "the" language.
    const DOMINANCE: f32 = 0.7;
    const WINDOW: usize = 6;

    fn hint(&self, seconds: f32) -> Option<&str> {
        if seconds >= Self::SHORT_SECS {
            return None;
        }
        let total: f32 = self.recent.iter().map(|(_, secs)| secs).sum();
        if total < Self::MIN_EVIDENCE_SECS {
            return None;
        }
        let share = |language: &str| -> f32 {
            self.recent
                .iter()
                .filter(|(l, _)| l == language)
                .map(|(_, secs)| secs)
                .sum()
        };
        self.recent
            .iter()
            .map(|(language, _)| language.as_str())
            .find(|language| share(language) / total >= Self::DOMINANCE)
    }

    fn observe(&mut self, language: &str, seconds: f32) {
        self.recent.push_back((language.to_string(), seconds));
        while self.recent.len() > Self::WINDOW {
            self.recent.pop_front();
        }
    }
}

fn translate(
    mut translator: Box<dyn Translator>,
    jobs: Receiver<TranslateJob>,
    events: &Sender<Event>,
    settings: &Settings,
    cancelled: &AtomicBool,
) {
    let mut history: VecDeque<Exchange> = VecDeque::new();
    while let Ok(job) = jobs.recv() {
        if cancelled.load(Ordering::Relaxed) {
            continue;
        }
        let clock = Instant::now();
        let request = TranslateRequest {
            text: &job.text,
            source_language: job.language.as_deref(),
            target_language: &settings.target_language,
            context: history.make_contiguous(),
            glossary: &settings.glossary,
        };
        let mut on_delta = |text: &str| {
            let _ = events.send(Event::TranslationDelta {
                id: job.id,
                text: text.to_string(),
            });
        };
        match translator.translate(&request, &mut on_delta) {
            Ok(text) => {
                let text = text.trim().to_string();
                let _ = events.send(Event::Translation(Translation {
                    id: job.id,
                    text: text.clone(),
                    translate_time: clock.elapsed(),
                }));
                history.push_back(Exchange {
                    source: job.text,
                    target: text,
                });
                while history.len() > settings.context_sentences {
                    history.pop_front();
                }
            }
            Err(e) => {
                let _ = events.send(Event::Error(format!("translation: {e:#}")));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;
    use crate::audio::samples_for_ms;
    use crate::stt::SttOutput;
    use crate::vad::EnergyVad;

    /// Plays a fixed buffer, then ends.
    struct Clip {
        samples: Vec<f32>,
        pos: usize,
        stopped: Arc<AtomicBool>,
    }

    impl AudioSource for Clip {
        fn describe(&self) -> String {
            "test clip".into()
        }
        fn read(&mut self, buf: &mut [f32]) -> Result<usize> {
            if self.stopped.load(Ordering::Relaxed) {
                return Ok(0);
            }
            let n = buf.len().min(self.samples.len() - self.pos);
            buf[..n].copy_from_slice(&self.samples[self.pos..self.pos + n]);
            self.pos += n;
            Ok(n)
        }
        fn stopper(&self) -> Stopper {
            let stopped = self.stopped.clone();
            Stopper::new(move || stopped.store(true, Ordering::Relaxed))
        }
    }

    /// "Recognizes" scripted lines, one per final utterance.
    struct Script {
        lines: VecDeque<(&'static str, &'static str)>,
    }

    impl SttEngine for Script {
        fn transcribe(&mut self, req: &SttRequest<'_>) -> Result<SttOutput> {
            if req.partial {
                return Ok(SttOutput {
                    text: "…".into(),
                    language: None,
                });
            }
            let (language, text) = self.lines.pop_front().expect("more utterances than lines");
            Ok(SttOutput {
                text: text.into(),
                language: Some(language.into()),
            })
        }
    }

    /// Records what it was asked and answers with a marker.
    struct Echo {
        seen_context: Arc<Mutex<Vec<usize>>>,
    }

    impl Translator for Echo {
        fn translate(
            &mut self,
            req: &TranslateRequest<'_>,
            on_delta: &mut dyn FnMut(&str),
        ) -> Result<String> {
            self.seen_context.lock().unwrap().push(req.context.len());
            if req.text == "fail" {
                anyhow::bail!("boom");
            }
            on_delta("ko:");
            Ok(format!("ko:{}", req.text))
        }
    }

    fn clip(utterances: usize) -> Clip {
        let mut samples = Vec::new();
        for _ in 0..utterances {
            samples.extend((0..samples_for_ms(600)).map(|i| if i % 2 == 0 { 0.5 } else { -0.5 }));
            samples.extend(vec![0.0; samples_for_ms(900)]);
        }
        Clip {
            samples,
            pos: 0,
            stopped: Default::default(),
        }
    }

    fn settings() -> Settings {
        Settings {
            segmenter: SegmenterConfig::default(),
            source_language: None,
            target_language: "ko".into(),
            context_sentences: 2,
            glossary: Vec::new(),
            filter: FilterConfig {
                blocklist: vec!["Thank you for watching.".into()],
                max_repeats: 0,
            },
        }
    }

    fn run(lines: &[(&'static str, &'static str)], translate: bool) -> (Vec<Event>, Vec<usize>) {
        let seen_context = Arc::new(Mutex::new(Vec::new()));
        let pipeline = Pipeline::start(Parts {
            source: Box::new(clip(lines.len())),
            vad: Box::new(EnergyVad::new(0.1)),
            stt: Box::new(Script {
                lines: lines.iter().copied().collect(),
            }),
            translator: translate.then(|| {
                Box::new(Echo {
                    seen_context: seen_context.clone(),
                }) as Box<dyn Translator>
            }),
            settings: settings(),
        });
        let events: Vec<Event> = pipeline.events().iter().collect();
        pipeline.join();
        let seen = seen_context.lock().unwrap().clone();
        (events, seen)
    }

    fn summary(events: &[Event]) -> Vec<String> {
        events
            .iter()
            .filter_map(|e| match e {
                Event::Transcript(t) => Some(format!("src {} {}", t.id, t.text)),
                Event::Translation(t) => Some(format!("dst {} {}", t.id, t.text)),
                Event::Discarded { id } => Some(format!("drop {id}")),
                Event::Error(_) => Some("error".into()),
                Event::Finished => Some("finished".into()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn transcribes_and_translates_each_utterance_in_order() {
        let (events, seen_context) = run(
            &[
                ("en", "one"),
                ("en", "two"),
                ("ja", "three"),
                ("en", "four"),
            ],
            true,
        );
        let mut summary = summary(&events);
        assert_eq!(summary.pop().as_deref(), Some("finished"));
        // The two stages interleave freely; each stream on its own is ordered.
        let of = |prefix: &str| -> Vec<String> {
            summary
                .iter()
                .filter(|s| s.starts_with(prefix))
                .cloned()
                .collect()
        };
        assert_eq!(
            of("src"),
            ["src 0 one", "src 1 two", "src 2 three", "src 3 four"]
        );
        assert_eq!(
            of("dst"),
            [
                "dst 0 ko:one",
                "dst 1 ko:two",
                "dst 2 ko:three",
                "dst 3 ko:four"
            ]
        );
        // Context grows up to `context_sentences` and then slides.
        assert_eq!(seen_context, [0, 1, 2, 2]);
        assert!(
            events
                .iter()
                .any(|e| matches!(e, Event::TranslationDelta { .. }))
        );
    }

    #[test]
    fn speech_already_in_the_target_language_is_not_translated() {
        let (events, seen_context) = run(&[("ko", "안녕하세요")], true);
        assert_eq!(summary(&events), ["src 0 안녕하세요", "finished"]);
        assert!(seen_context.is_empty());
        assert!(
            events
                .iter()
                .any(|e| matches!(e, Event::Transcript(t) if !t.will_translate))
        );
    }

    #[test]
    fn hallucinations_are_dropped_before_translation() {
        let (events, _) = run(&[("en", "Thank you for watching."), ("en", "real")], true);
        let summary = summary(&events);
        assert_eq!(summary[0], "drop 0");
        assert!(summary.contains(&"dst 1 ko:real".to_string()));
        assert!(!summary.iter().any(|s| s.contains("watching")));
    }

    #[test]
    fn a_failed_translation_does_not_stop_the_pipeline() {
        let (events, _) = run(&[("en", "fail"), ("en", "next")], true);
        let summary = summary(&events);
        assert!(summary.contains(&"error".to_string()));
        assert!(summary.contains(&"dst 1 ko:next".to_string()));
        assert_eq!(summary.last().map(String::as_str), Some("finished"));
    }

    #[test]
    fn short_utterances_borrow_the_recent_language() {
        let mut languages = LanguageTracker::default();
        assert_eq!(languages.hint(1.0), None, "no history yet");
        languages.observe("ja", 5.0);
        assert_eq!(languages.hint(1.0), None, "not enough evidence yet");
        languages.observe("ja", 8.0);
        assert_eq!(languages.hint(1.0), Some("ja"));
        assert_eq!(
            languages.hint(10.0),
            None,
            "long utterances are identified afresh"
        );

        // The stream switches to English: the hint follows once English dominates.
        languages.observe("en", 9.0);
        assert_eq!(languages.hint(1.0), None, "mixed history gives no hint");
        for _ in 0..5 {
            languages.observe("en", 9.0);
        }
        assert_eq!(languages.hint(1.0), Some("en"));
    }

    #[test]
    fn works_without_a_translator() {
        let (events, _) = run(&[("en", "one"), ("en", "two")], false);
        assert_eq!(summary(&events), ["src 0 one", "src 1 two", "finished"]);
    }
}
