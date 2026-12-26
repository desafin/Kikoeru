//! Audio from a WAV file: for trying models on a fixed clip and for tests.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use hound::{SampleFormat, WavReader};
use kikoeru_core::audio::{AudioSource, SAMPLE_RATE, Stopper};
use kikoeru_core::config::EngineSpec;
use kikoeru_core::registry::BuildContext;
use rubato::audioadapter_buffers::direct::InterleavedSlice;
use rubato::{Fft, FixedSync, Resampler};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Params {
    path: PathBuf,
    /// Deliver audio at playback speed, as a live source would. Otherwise the
    /// file is processed as fast as the engines allow.
    #[serde(default)]
    realtime: bool,
}

pub fn build(spec: &EngineSpec, _ctx: &BuildContext<'_>) -> Result<Box<dyn AudioSource>> {
    let params: Params = spec.params()?;
    Ok(Box::new(WavSource::open(&params.path, params.realtime)?))
}

pub struct WavSource {
    name: String,
    samples: Vec<f32>,
    pos: usize,
    realtime: bool,
    started: Option<Instant>,
    stopped: Arc<AtomicBool>,
}

impl WavSource {
    pub fn open(path: &Path, realtime: bool) -> Result<Self> {
        let samples =
            load_mono_16k(path).with_context(|| format!("cannot read {}", path.display()))?;
        Ok(Self {
            name: path.display().to_string(),
            samples,
            pos: 0,
            realtime,
            started: None,
            stopped: Arc::default(),
        })
    }
}

impl AudioSource for WavSource {
    fn describe(&self) -> String {
        let seconds = self.samples.len() as f32 / SAMPLE_RATE as f32;
        format!("{} ({seconds:.1} s)", self.name)
    }

    fn read(&mut self, buf: &mut [f32]) -> Result<usize> {
        if self.stopped.load(Ordering::Relaxed) {
            return Ok(0);
        }
        let n = buf.len().min(self.samples.len() - self.pos);
        if self.realtime && n > 0 {
            let started = *self.started.get_or_insert_with(Instant::now);
            let due = Duration::from_secs_f64((self.pos + n) as f64 / SAMPLE_RATE as f64);
            std::thread::sleep(due.saturating_sub(started.elapsed()));
        }
        buf[..n].copy_from_slice(&self.samples[self.pos..self.pos + n]);
        self.pos += n;
        Ok(n)
    }

    fn stopper(&self) -> Stopper {
        let stopped = self.stopped.clone();
        Stopper::new(move || stopped.store(true, Ordering::Relaxed))
    }
}

fn load_mono_16k(path: &Path) -> Result<Vec<f32>> {
    let mut reader = WavReader::open(path)?;
    let spec = reader.spec();
    let interleaved: Vec<f32> = match spec.sample_format {
        SampleFormat::Float => reader.samples::<f32>().collect::<Result<_, _>>()?,
        SampleFormat::Int => {
            let scale = 1.0 / (1u64 << (spec.bits_per_sample - 1)) as f32;
            reader
                .samples::<i32>()
                .map(|sample| sample.map(|v| v as f32 * scale))
                .collect::<Result<_, _>>()?
        }
    };
    let channels = spec.channels as usize;
    if channels == 0 || spec.sample_rate == 0 {
        bail!("invalid WAV header");
    }
    let mono: Vec<f32> = interleaved
        .chunks_exact(channels)
        .map(|frame| frame.iter().sum::<f32>() / channels as f32)
        .collect();
    if spec.sample_rate == SAMPLE_RATE {
        return Ok(mono);
    }

    let mut resampler = Fft::<f32>::new(
        spec.sample_rate as usize,
        SAMPLE_RATE as usize,
        1024,
        1,
        FixedSync::Both,
    )?;
    let input = InterleavedSlice::new(&mono, 1, mono.len())?;
    Ok(resampler.process_all(&input, mono.len(), None)?.take_data())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_sine(path: &Path, rate: u32, channels: u16, seconds: f32, hz: f32) {
        let spec = hound::WavSpec {
            channels,
            sample_rate: rate,
            bits_per_sample: 16,
            sample_format: SampleFormat::Int,
        };
        let mut writer = hound::WavWriter::create(path, spec).unwrap();
        for i in 0..(rate as f32 * seconds) as usize {
            let value = (i as f32 * hz * std::f32::consts::TAU / rate as f32).sin();
            for _ in 0..channels {
                writer.write_sample((value * 16000.0) as i16).unwrap();
            }
        }
        writer.finalize().unwrap();
    }

    fn zero_crossings(samples: &[f32]) -> usize {
        samples
            .windows(2)
            .filter(|w| w[0] <= 0.0 && w[1] > 0.0)
            .count()
    }

    #[test]
    fn stereo_48k_becomes_mono_16k_with_pitch_and_length_intact() {
        let path = std::env::temp_dir().join(format!("kikoeru-wav-{}.wav", std::process::id()));
        write_sine(&path, 48_000, 2, 2.0, 440.0);
        let mut source = WavSource::open(&path, false).unwrap();
        std::fs::remove_file(&path).unwrap();

        let mut samples = Vec::new();
        let mut buf = [0.0f32; 1000];
        loop {
            let n = source.read(&mut buf).unwrap();
            if n == 0 {
                break;
            }
            samples.extend_from_slice(&buf[..n]);
        }
        let seconds = samples.len() as f32 / SAMPLE_RATE as f32;
        assert!((seconds - 2.0).abs() < 0.05, "{seconds} s");
        // 440 Hz for one second in the middle of the clip.
        let middle = &samples[8000..24000];
        assert!(
            (435..=445).contains(&zero_crossings(middle)),
            "{}",
            zero_crossings(middle)
        );
        let peak = middle.iter().fold(0.0f32, |m, s| m.max(s.abs()));
        assert!((0.4..0.6).contains(&peak), "peak {peak}");
    }

    #[test]
    fn stopping_ends_the_stream() {
        let path = std::env::temp_dir().join(format!("kikoeru-stop-{}.wav", std::process::id()));
        write_sine(&path, 16_000, 1, 1.0, 440.0);
        let mut source = WavSource::open(&path, false).unwrap();
        std::fs::remove_file(&path).unwrap();
        let mut buf = [0.0f32; 100];
        assert_eq!(source.read(&mut buf).unwrap(), 100);
        source.stopper().stop();
        assert_eq!(source.read(&mut buf).unwrap(), 0);
    }
}
