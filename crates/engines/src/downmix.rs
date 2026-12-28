//! From a sound device's own format to the pipeline's: interleaved `f32`
//! frames at any rate and channel count in, mono at 16 kHz out.
//!
//! PipeWire converts for us. WASAPI hands out what the device runs at, so the
//! Windows capture passes its audio through here.

use anyhow::{Result, bail};
use kikoeru_core::audio::SAMPLE_RATE;
use rubato::audioadapter_buffers::direct::InterleavedSlice;
use rubato::{Fft, FixedSync, Resampler};

/// Bits of a Windows channel mask (`dwChannelMask`), which says what each
/// channel of a frame is, in ascending order of the bits that are set.
const FRONT_LEFT: u32 = 0x1;
const FRONT_RIGHT: u32 = 0x2;
const FRONT_CENTER: u32 = 0x4;
const LOW_FREQUENCY: u32 = 0x8;

/// How much of each channel goes into the mono signal.
///
/// Speech is mixed to the front: stereo sound keeps its level, dialogue in a
/// centre channel stays nearly as loud, and the surrounds sit behind them (the
/// usual ITU downmix, folded once more to mono). A plain average would make a
/// stereo video played on a 7.1 headset four times quieter.
///
/// A `mask` that does not describe `channels` channels (a microphone array
/// has none) gives the average instead.
pub fn downmix_weights(channels: usize, mask: u32) -> Vec<f32> {
    if channels == 1 {
        return vec![1.0];
    }
    let mut weights = Vec::with_capacity(channels);
    if mask.count_ones() as usize == channels {
        for bit in (0..u32::BITS).map(|n| 1 << n).filter(|bit| mask & bit != 0) {
            weights.push(match bit {
                FRONT_LEFT | FRONT_RIGHT => 0.5,
                FRONT_CENTER => std::f32::consts::FRAC_1_SQRT_2,
                LOW_FREQUENCY => 0.0,
                _ => 0.5 * std::f32::consts::FRAC_1_SQRT_2,
            });
        }
    }
    if weights.is_empty() {
        weights = vec![1.0 / channels as f32; channels];
    }
    weights
}

/// Mixes a stream down to mono and resamples it to [`SAMPLE_RATE`]. Audio
/// goes in as it arrives, in pieces of any length.
pub struct MonoResampler {
    weights: Vec<f32>,
    /// `None` if the device already runs at the pipeline's rate.
    resampler: Option<Fft<f32>>,
    /// Mono samples at the device's rate, waiting for enough of them to
    /// resample.
    waiting: Vec<f32>,
}

impl MonoResampler {
    /// For frames of `weights.len()` channels at `sample_rate`.
    pub fn new(sample_rate: u32, weights: Vec<f32>) -> Result<Self> {
        if sample_rate == 0 || weights.is_empty() {
            bail!(
                "cannot convert audio of {sample_rate} Hz with {} channels",
                weights.len()
            );
        }
        let resampler = match sample_rate == SAMPLE_RATE {
            true => None,
            false => Some(Fft::new(
                sample_rate as usize,
                SAMPLE_RATE as usize,
                1024,
                1,
                FixedSync::Both,
            )?),
        };
        Ok(Self {
            weights,
            resampler,
            waiting: Vec::new(),
        })
    }

    /// Converts `interleaved` frames and appends what is ready to `out`. The
    /// resampler works on blocks, so the last few milliseconds stay inside
    /// until more audio follows.
    pub fn push(&mut self, interleaved: &[f32], out: &mut Vec<f32>) -> Result<()> {
        let mono = interleaved.chunks_exact(self.weights.len()).map(|frame| {
            frame
                .iter()
                .zip(&self.weights)
                .map(|(s, w)| s * w)
                .sum::<f32>()
        });
        self.waiting.extend(mono);
        self.resample(out)
    }

    /// As [`MonoResampler::push`] with `frames` frames of silence.
    pub fn push_silence(&mut self, frames: usize, out: &mut Vec<f32>) -> Result<()> {
        self.waiting.resize(self.waiting.len() + frames, 0.0);
        self.resample(out)
    }

    fn resample(&mut self, out: &mut Vec<f32>) -> Result<()> {
        let Some(resampler) = &mut self.resampler else {
            out.append(&mut self.waiting);
            return Ok(());
        };
        let mut used = 0;
        loop {
            let (needed, made) = (
                resampler.input_frames_next(),
                resampler.output_frames_next(),
            );
            let Some(block) = self.waiting.get(used..used + needed) else {
                break;
            };
            let start = out.len();
            out.resize(start + made, 0.0);
            let input = InterleavedSlice::new(block, 1, needed)?;
            let mut output = InterleavedSlice::new_mut(&mut out[start..], 1, made)?;
            let (read, written) = resampler.process_into_buffer(&input, &mut output, None)?;
            out.truncate(start + written);
            used += read;
        }
        self.waiting.drain(..used);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STEREO: u32 = FRONT_LEFT | FRONT_RIGHT;
    const SURROUND_5_1: u32 = STEREO | FRONT_CENTER | LOW_FREQUENCY | 0x10 | 0x20;

    /// `seconds` of a sine on every channel.
    fn sine(rate: u32, channels: usize, seconds: f32, hz: f32) -> Vec<f32> {
        (0..(rate as f32 * seconds) as usize)
            .flat_map(|i| {
                let value = (i as f32 * hz * std::f32::consts::TAU / rate as f32).sin() * 0.5;
                std::iter::repeat_n(value, channels)
            })
            .collect()
    }

    fn zero_crossings(samples: &[f32]) -> usize {
        samples
            .windows(2)
            .filter(|w| w[0] <= 0.0 && w[1] > 0.0)
            .count()
    }

    fn convert(rate: u32, weights: Vec<f32>, audio: &[f32], piece: usize) -> Vec<f32> {
        let mut resampler = MonoResampler::new(rate, weights).unwrap();
        let mut out = Vec::new();
        for piece in audio.chunks(piece) {
            resampler.push(piece, &mut out).unwrap();
        }
        out
    }

    #[test]
    fn stereo_keeps_its_level_and_surround_does_not_drown_it() {
        assert_eq!(downmix_weights(1, FRONT_CENTER), [1.0]);
        assert_eq!(downmix_weights(2, STEREO), [0.5, 0.5]);
        let surround = downmix_weights(6, SURROUND_5_1);
        assert_eq!(surround[..2], [0.5, 0.5]);
        assert!(surround[2] > 0.7, "dialogue in the centre stays loud");
        assert_eq!(surround[3], 0.0, "the subwoofer carries no speech");
        assert!(surround[4] > 0.0 && surround[4] < 0.5);
    }

    #[test]
    fn a_mask_that_does_not_fit_gives_the_average() {
        assert_eq!(downmix_weights(4, 0), [0.25; 4]);
        assert_eq!(downmix_weights(2, SURROUND_5_1), [0.5, 0.5]);
    }

    #[test]
    fn stereo_48k_becomes_mono_16k_with_pitch_and_level_intact() {
        let audio = sine(48_000, 2, 2.0, 440.0);
        let out = convert(48_000, downmix_weights(2, STEREO), &audio, 960);
        let seconds = out.len() as f32 / SAMPLE_RATE as f32;
        assert!((seconds - 2.0).abs() < 0.05, "{seconds} s");
        // 440 Hz for one second in the middle.
        let middle = &out[8000..24000];
        assert!(
            (435..=445).contains(&zero_crossings(middle)),
            "{}",
            zero_crossings(middle)
        );
        let peak = middle.iter().fold(0.0f32, |m, s| m.max(s.abs()));
        assert!((0.45..0.55).contains(&peak), "peak {peak}");
    }

    #[test]
    fn rates_that_do_not_divide_evenly_keep_their_length() {
        let audio = sine(44_100, 1, 2.0, 440.0);
        let out = convert(44_100, vec![1.0], &audio, 441);
        let seconds = out.len() as f32 / SAMPLE_RATE as f32;
        assert!((seconds - 2.0).abs() < 0.05, "{seconds} s");
        assert!((435..=445).contains(&zero_crossings(&out[8000..24000])));
    }

    #[test]
    fn the_size_of_the_pieces_does_not_change_the_result() {
        let audio = sine(48_000, 2, 1.0, 300.0);
        let whole = convert(48_000, vec![0.5, 0.5], &audio, audio.len());
        // Pieces of 7 frames, as awkward as a device could deliver.
        assert_eq!(convert(48_000, vec![0.5, 0.5], &audio, 14), whole);
    }

    #[test]
    fn audio_at_the_pipeline_rate_passes_straight_through() {
        let audio = sine(SAMPLE_RATE, 2, 0.1, 440.0);
        let out = convert(SAMPLE_RATE, vec![0.5, 0.5], &audio, 100);
        assert_eq!(out.len(), audio.len() / 2);
        assert_eq!(out[10], audio[20]);
    }

    #[test]
    fn silence_takes_as_long_as_it_lasted() {
        let mut resampler = MonoResampler::new(48_000, vec![0.5, 0.5]).unwrap();
        let mut out = Vec::new();
        for _ in 0..10 {
            resampler.push_silence(4800, &mut out).unwrap();
        }
        let seconds = out.len() as f32 / SAMPLE_RATE as f32;
        assert!((seconds - 1.0).abs() < 0.05, "{seconds} s");
        assert!(out.iter().all(|sample| *sample == 0.0));
    }

    #[test]
    fn a_format_without_channels_is_refused() {
        assert!(MonoResampler::new(48_000, Vec::new()).is_err());
        assert!(MonoResampler::new(0, vec![1.0]).is_err());
    }
}
