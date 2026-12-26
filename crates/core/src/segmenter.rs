//! Cuts a continuous audio stream into utterances using a [`Vad`].
//!
//! This is where the speed/quality trade-off of a profile mostly lives: short
//! silences and short maximum lengths give low latency, long ones give the
//! recognizer and translator whole sentences to work with.

use std::collections::VecDeque;
use std::time::Duration;

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::audio::{SAMPLE_RATE, samples_for_ms};
use crate::vad::Vad;

/// A frame scoring this far below `speech_threshold` counts as silence.
/// Scores in between neither start nor interrupt a pause.
const SILENCE_HYSTERESIS: f32 = 0.15;
/// Silence kept after the last word so it is not clipped.
const TAIL_MS: u32 = 100;
/// A forced cut looks for the quietest frame in this last fraction of the utterance.
const CUT_SEARCH_FRACTION: f32 = 0.4;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SegmenterConfig {
    /// VAD probability at or above which a frame is speech.
    pub speech_threshold: f32,
    /// Utterances with less speech than this are discarded as noise.
    pub min_speech_ms: u32,
    /// Pause length that ends an utterance.
    pub min_silence_ms: u32,
    /// Longer utterances are cut at their quietest recent point.
    pub max_utterance_ms: u32,
    /// Audio kept from before speech was detected, so onsets are not clipped.
    pub pre_roll_ms: u32,
    /// Emit the utterance-so-far this often while it is still being spoken.
    /// 0 disables interim results.
    pub partial_interval_ms: u32,
}

impl Default for SegmenterConfig {
    fn default() -> Self {
        Self {
            speech_threshold: 0.5,
            min_speech_ms: 250,
            min_silence_ms: 500,
            max_utterance_ms: 12_000,
            pre_roll_ms: 200,
            partial_interval_ms: 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Segment {
    /// Snapshot of an utterance still in progress. Superseded by a later
    /// `Partial`, `Final` or `Cancelled` with the same id.
    Partial { id: u64, audio: Vec<f32> },
    /// A complete utterance. `start`/`end` are offsets into the stream.
    Final {
        id: u64,
        start: Duration,
        end: Duration,
        audio: Vec<f32>,
    },
    /// An utterance that had partials turned out to be noise.
    Cancelled { id: u64 },
}

pub struct Segmenter {
    vad: Box<dyn Vad>,
    cfg: SegmenterConfig,
    frame_len: usize,
    /// Samples received but not yet forming a whole VAD frame.
    carry: Vec<f32>,
    pre_roll: VecDeque<f32>,
    /// Stream position: samples scored by the VAD so far.
    position: u64,
    next_id: u64,
    current: Option<Utterance>,
}

struct Utterance {
    id: u64,
    start_sample: u64,
    audio: Vec<f32>,
    /// Pre-roll samples at the head of `audio`; `probs` covers what follows.
    lead: usize,
    probs: Vec<f32>,
    speech_frames: usize,
    /// Length of the pause the utterance currently ends with, in frames.
    silence_run: usize,
    partial_sent_at: usize,
    had_partial: bool,
}

impl Segmenter {
    pub fn new(vad: Box<dyn Vad>, cfg: SegmenterConfig) -> Self {
        let frame_len = vad.frame_len();
        Self {
            vad,
            cfg,
            frame_len,
            carry: Vec::new(),
            pre_roll: VecDeque::new(),
            position: 0,
            next_id: 0,
            current: None,
        }
    }

    /// Feeds stream audio; completed and interim segments are appended to `out`.
    pub fn push(&mut self, samples: &[f32], out: &mut Vec<Segment>) -> Result<()> {
        self.carry.extend_from_slice(samples);
        let carry = std::mem::take(&mut self.carry);
        let mut frames = carry.chunks_exact(self.frame_len);
        for frame in &mut frames {
            self.on_frame(frame, out)?;
        }
        self.carry = frames.remainder().to_vec();
        Ok(())
    }

    /// Ends the stream: an utterance in progress is emitted as it stands.
    pub fn flush(&mut self, out: &mut Vec<Segment>) {
        self.carry.clear();
        if let Some(utt) = self.current.take() {
            self.emit(utt, out);
        }
    }

    fn on_frame(&mut self, frame: &[f32], out: &mut Vec<Segment>) -> Result<()> {
        let prob = self.vad.speech_prob(frame)?;
        self.position += frame.len() as u64;
        let is_speech = prob >= self.cfg.speech_threshold;
        let frame_len = self.frame_len;

        let Some(utt) = &mut self.current else {
            if is_speech {
                let lead = self.pre_roll.len();
                let mut audio: Vec<f32> = self.pre_roll.drain(..).collect();
                audio.extend_from_slice(frame);
                self.current = Some(Utterance {
                    id: self.next_id,
                    start_sample: self.position - audio.len() as u64,
                    audio,
                    lead,
                    probs: vec![prob],
                    speech_frames: 1,
                    silence_run: 0,
                    partial_sent_at: 0,
                    had_partial: false,
                });
                self.next_id += 1;
            } else {
                self.remember_pre_roll(frame);
            }
            return Ok(());
        };

        utt.audio.extend_from_slice(frame);
        utt.probs.push(prob);
        if is_speech {
            utt.speech_frames += 1;
            utt.silence_run = 0;
        } else if utt.silence_run > 0 || prob < self.cfg.speech_threshold - SILENCE_HYSTERESIS {
            utt.silence_run += 1;
        }

        let silence_run = utt.silence_run;
        let len = utt.audio.len();
        let since_partial = len - utt.partial_sent_at;

        if frames_ms(silence_run, frame_len) >= self.cfg.min_silence_ms {
            let mut utt = self.current.take().expect("utterance in progress");
            let tail_frames = samples_for_ms(TAIL_MS).div_ceil(self.frame_len);
            let trim = silence_run.saturating_sub(tail_frames) * self.frame_len;
            let trimmed: Vec<f32> = utt.audio.drain(len - trim..).collect();
            self.remember_pre_roll(&trimmed);
            self.emit(utt, out);
        } else if len >= samples_for_ms(self.cfg.max_utterance_ms) {
            self.force_cut(out);
        } else if self.cfg.partial_interval_ms > 0
            && silence_run == 0
            && since_partial >= samples_for_ms(self.cfg.partial_interval_ms)
        {
            utt.partial_sent_at = len;
            utt.had_partial = true;
            out.push(Segment::Partial {
                id: utt.id,
                audio: utt.audio.clone(),
            });
        }
        Ok(())
    }

    fn remember_pre_roll(&mut self, samples: &[f32]) {
        let keep = samples_for_ms(self.cfg.pre_roll_ms);
        self.pre_roll.extend(samples);
        let excess = self.pre_roll.len().saturating_sub(keep);
        self.pre_roll.drain(..excess);
    }

    /// Splits an over-long utterance at the least speech-like recent frame.
    /// The first part is emitted; the rest carries on as a new utterance.
    fn force_cut(&mut self, out: &mut Vec<Segment>) {
        let mut head = self.current.take().expect("utterance in progress");
        let frames = head.probs.len();
        let search_from = ((frames as f32) * (1.0 - CUT_SEARCH_FRACTION)) as usize;
        let cut_frame = (search_from.max(1)..frames)
            .min_by(|&a, &b| head.probs[a].total_cmp(&head.probs[b]))
            .unwrap_or(frames);
        let cut_sample = head.lead + cut_frame * self.frame_len;

        let tail_audio = head.audio.split_off(cut_sample);
        let tail_probs = head.probs.split_off(cut_frame);
        let threshold = self.cfg.speech_threshold;
        let tail = Utterance {
            id: self.next_id,
            start_sample: head.start_sample + cut_sample as u64,
            audio: tail_audio,
            lead: 0,
            speech_frames: tail_probs.iter().filter(|&&p| p >= threshold).count(),
            silence_run: tail_probs
                .iter()
                .rev()
                .take_while(|&&p| p < threshold)
                .count(),
            probs: tail_probs,
            partial_sent_at: 0,
            had_partial: false,
        };
        self.next_id += 1;
        head.speech_frames -= tail.speech_frames;

        self.emit(head, out);
        self.current = Some(tail);
    }

    fn emit(&self, utt: Utterance, out: &mut Vec<Segment>) {
        if frames_ms(utt.speech_frames, self.frame_len) < self.cfg.min_speech_ms {
            if utt.had_partial {
                out.push(Segment::Cancelled { id: utt.id });
            }
            return;
        }
        let at = |samples: u64| Duration::from_secs_f64(samples as f64 / SAMPLE_RATE as f64);
        out.push(Segment::Final {
            id: utt.id,
            start: at(utt.start_sample),
            end: at(utt.start_sample + utt.audio.len() as u64),
            audio: utt.audio,
        });
    }
}

fn frames_ms(frames: usize, frame_len: usize) -> u32 {
    (frames * frame_len * 1000 / SAMPLE_RATE as usize) as u32
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vad::EnergyVad;

    fn segmenter(cfg: SegmenterConfig) -> Segmenter {
        Segmenter::new(Box::new(EnergyVad::new(0.1)), cfg)
    }

    fn tone(ms: u32) -> Vec<f32> {
        (0..samples_for_ms(ms))
            .map(|i| if i % 2 == 0 { 0.5 } else { -0.5 })
            .collect()
    }

    fn silence(ms: u32) -> Vec<f32> {
        vec![0.0; samples_for_ms(ms)]
    }

    fn run(seg: &mut Segmenter, chunks: &[Vec<f32>]) -> Vec<Segment> {
        let mut out = Vec::new();
        for chunk in chunks {
            // Odd-sized pieces, so frames straddle push() calls.
            for piece in chunk.chunks(777) {
                seg.push(piece, &mut out).unwrap();
            }
        }
        seg.flush(&mut out);
        out
    }

    fn finals(segments: &[Segment]) -> Vec<(u64, Duration, Duration, usize)> {
        segments
            .iter()
            .filter_map(|s| match s {
                Segment::Final {
                    id,
                    start,
                    end,
                    audio,
                } => Some((*id, *start, *end, audio.len())),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn silence_produces_nothing() {
        let mut seg = segmenter(SegmenterConfig::default());
        assert!(run(&mut seg, &[silence(3000)]).is_empty());
    }

    #[test]
    fn utterance_ends_after_pause_and_keeps_pre_roll() {
        let mut seg = segmenter(SegmenterConfig::default());
        let out = run(&mut seg, &[silence(1000), tone(1500), silence(2000)]);
        let finals = finals(&out);
        assert_eq!(finals.len(), 1);
        let (_, start, end, len) = finals[0];
        // Starts up to pre_roll (200 ms) before the tone, ends shortly after it.
        assert!((780..=1000).contains(&start.as_millis()), "start {start:?}");
        assert!((2500..=2700).contains(&end.as_millis()), "end {end:?}");
        assert_eq!(len, samples_for_ms((end - start).as_millis() as u32));
    }

    #[test]
    fn short_blip_is_discarded() {
        let mut seg = segmenter(SegmenterConfig::default());
        assert!(run(&mut seg, &[silence(500), tone(90), silence(1500)]).is_empty());
    }

    #[test]
    fn short_pause_does_not_split() {
        let mut seg = segmenter(SegmenterConfig::default());
        let out = run(
            &mut seg,
            &[tone(800), silence(300), tone(800), silence(1500)],
        );
        assert_eq!(finals(&out).len(), 1);
    }

    #[test]
    fn long_speech_is_cut_into_contiguous_pieces() {
        let cfg = SegmenterConfig {
            max_utterance_ms: 3000,
            ..Default::default()
        };
        let mut seg = segmenter(cfg);
        let out = run(&mut seg, &[tone(10_000), silence(1500)]);
        let finals = finals(&out);
        assert!(finals.len() >= 4, "{finals:?}");
        for pair in finals.windows(2) {
            assert_eq!(
                pair[0].2, pair[1].1,
                "pieces must not overlap or leave gaps"
            );
            assert_eq!(pair[0].0 + 1, pair[1].0);
        }
        assert!(finals.iter().all(|f| f.3 <= samples_for_ms(3000)));
    }

    #[test]
    fn forced_cut_prefers_a_pause() {
        let cfg = SegmenterConfig {
            max_utterance_ms: 3000,
            ..Default::default()
        };
        let mut seg = segmenter(cfg);
        // The 300 ms gap is too short to end the utterance but is the best cut point.
        let out = run(
            &mut seg,
            &[tone(2200), silence(300), tone(2000), silence(1500)],
        );
        let finals = finals(&out);
        assert_eq!(finals.len(), 2, "{finals:?}");
        assert!(
            (2200..=2500).contains(&finals[0].2.as_millis()),
            "{finals:?}"
        );
    }

    #[test]
    fn partials_share_the_id_of_their_final() {
        let cfg = SegmenterConfig {
            partial_interval_ms: 500,
            ..Default::default()
        };
        let mut seg = segmenter(cfg);
        let out = run(&mut seg, &[tone(2000), silence(1500)]);
        let partials: Vec<_> = out
            .iter()
            .filter_map(|s| match s {
                Segment::Partial { id, audio } => Some((*id, audio.len())),
                _ => None,
            })
            .collect();
        assert!(partials.len() >= 3, "{partials:?}");
        assert!(
            partials.windows(2).all(|w| w[0].1 < w[1].1),
            "partials must grow"
        );
        let finals = finals(&out);
        assert_eq!(finals.len(), 1);
        assert!(partials.iter().all(|p| p.0 == finals[0].0));
        assert!(matches!(out.last(), Some(Segment::Final { .. })));
    }

    #[test]
    fn stream_end_flushes_the_open_utterance() {
        let mut seg = segmenter(SegmenterConfig::default());
        let out = run(&mut seg, &[tone(1000)]);
        assert_eq!(finals(&out).len(), 1);
    }
}
