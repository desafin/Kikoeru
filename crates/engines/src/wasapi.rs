//! Live capture through WASAPI: whatever is playing on an output device
//! (loopback), or a microphone.
//!
//! Windows hands out the device's own format, so the samples are mixed down
//! and resampled here ([`crate::downmix`]).

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow};
use kikoeru_core::audio::{AudioChoice, AudioSource, Stopper};
use kikoeru_core::config::EngineSpec;
use kikoeru_core::registry::BuildContext;
use wasapi::{DeviceEnumerator, Direction, SampleType, StreamMode, WaveFormat};

use crate::capture::{Capture, Devices, Params};
use crate::downmix::{MonoResampler, downmix_weights};

/// How often the capture thread collects what has arrived.
const POLL: Duration = Duration::from_millis(20);
/// Room in the device's buffer, in units of 100 ns: a second, so that a
/// delayed capture thread loses nothing.
const BUFFER_HNS: i64 = 10_000_000;
/// A device that has delivered nothing for this long is taken to be silent.
const SILENT_AFTER: Duration = Duration::from_millis(100);

pub fn build(spec: &EngineSpec, _ctx: &BuildContext<'_>) -> Result<Box<dyn AudioSource>> {
    let params: Params = spec.params()?;
    Ok(Box::new(WasapiSource::open(params)?))
}

pub struct WasapiSource {
    description: String,
    chunks: Receiver<Vec<f32>>,
    /// Samples received but not yet handed out.
    pending: Vec<f32>,
    pending_pos: usize,
    stop: Arc<AtomicBool>,
    /// Why the stream ended, if it was not asked to.
    failure: Arc<Mutex<Option<String>>>,
    thread: Option<JoinHandle<()>>,
}

impl WasapiSource {
    fn open(params: Params) -> Result<Self> {
        // A few seconds of slack; if the pipeline stalls longer, audio is dropped
        // rather than queued without bound.
        let (chunk_tx, chunks) = mpsc::sync_channel::<Vec<f32>>(256);
        let (ready_tx, ready_rx) = mpsc::channel::<Result<String>>();
        let stop = Arc::new(AtomicBool::new(false));
        let failure = Arc::new(Mutex::new(None));

        let thread = std::thread::Builder::new()
            .name("kikoeru-wasapi".into())
            .spawn({
                let (stop, failure) = (stop.clone(), failure.clone());
                move || {
                    if let Err(e) = run_stream(&params, &chunk_tx, &stop, &ready_tx) {
                        // Set before the channel closes (when `chunk_tx` is
                        // dropped), which is what makes `read` look here.
                        *failure.lock().unwrap() = Some(format!("{e:#}"));
                        let _ = ready_tx.send(Err(e));
                    }
                }
            })?;
        let description = ready_rx
            .recv()
            .context("the WASAPI thread ended unexpectedly")?
            .context("cannot capture audio through WASAPI")?;

        Ok(Self {
            description,
            chunks,
            pending: Vec::new(),
            pending_pos: 0,
            stop,
            failure,
            thread: Some(thread),
        })
    }
}

impl AudioSource for WasapiSource {
    fn describe(&self) -> String {
        self.description.clone()
    }

    fn read(&mut self, buf: &mut [f32]) -> Result<usize> {
        if self.pending_pos == self.pending.len() {
            match self.chunks.recv() {
                Ok(chunk) => {
                    self.pending = chunk;
                    self.pending_pos = 0;
                }
                // The capture thread is gone: stopped, or failed.
                Err(_) => {
                    return match self.failure.lock().unwrap().take() {
                        Some(reason) => Err(anyhow!(reason)),
                        None => Ok(0),
                    };
                }
            }
        }
        let n = buf.len().min(self.pending.len() - self.pending_pos);
        buf[..n].copy_from_slice(&self.pending[self.pending_pos..self.pending_pos + n]);
        self.pending_pos += n;
        Ok(n)
    }

    fn stopper(&self) -> Stopper {
        let stop = self.stop.clone();
        Stopper::new(move || stop.store(true, Ordering::Relaxed))
    }
}

impl Drop for WasapiSource {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Makes COM usable from any thread of the process. Windows keeps count, so
/// it is asked once.
fn com() -> Result<()> {
    static READY: OnceLock<Result<(), String>> = OnceLock::new();
    READY
        .get_or_init(|| windows_core::init_mta().map_err(|e| e.to_string()))
        .clone()
        .map_err(|reason| anyhow!("cannot start COM: {reason}"))
}

/// Opens the device and passes on what it captures until asked to stop.
/// Reports through `ready`, with words for the device, once the stream runs.
fn run_stream(
    params: &Params,
    chunks: &SyncSender<Vec<f32>>,
    stop: &AtomicBool,
    ready: &mpsc::Sender<Result<String>>,
) -> Result<()> {
    com()?;
    let enumerator = DeviceEnumerator::new().context("is the Windows Audio service running?")?;
    let device = match (params.target(), params.capture) {
        (Some(id), _) => enumerator
            .get_device(id)
            .with_context(|| format!("there is no audio device \"{id}\""))?,
        (None, Capture::Output) => enumerator
            .get_default_device(Direction::Render)
            .context("there is no output device")?,
        (None, Capture::Input) => enumerator
            .get_default_device(Direction::Capture)
            .context("there is no input device")?,
    };
    let name = device
        .get_friendlyname()
        .unwrap_or_else(|_| "unnamed".into());
    let description = match device.get_direction() {
        Direction::Render => format!("system audio ({name})"),
        Direction::Capture => format!("input device ({name})"),
    };

    let mut client = device.get_iaudioclient()?;
    // What the audio engine itself mixes in: always accepted, and 32-bit
    // float nearly everywhere. Where it is not, Windows converts the samples.
    let mix = client.get_mixformat()?;
    let (format, autoconvert) = match (mix.get_subformat(), mix.get_bitspersample()) {
        (Ok(SampleType::Float), 32) => (mix, false),
        _ => {
            let (rate, channels) = (mix.get_samplespersec(), mix.get_nchannels());
            let float = SampleType::Float;
            let format = WaveFormat::new(32, 32, float, rate as usize, channels as usize, None);
            (format, true)
        }
    };
    let channels = format.get_nchannels() as usize;
    let rate = format.get_samplespersec();
    let mut converter =
        MonoResampler::new(rate, downmix_weights(channels, format.get_dwchannelmask()))?;

    // Capturing from an output device is what makes this a loopback stream.
    // Polled rather than woken by events: loopback streams have not always
    // delivered events, and a few wake-ups a second cost nothing.
    let mode = StreamMode::PollingShared {
        autoconvert,
        buffer_duration_hns: BUFFER_HNS,
    };
    client
        .initialize_client(&format, Direction::Capture, mode, None)
        .with_context(|| format!("cannot open {name}"))?;
    let capture = client.get_audiocaptureclient()?;
    client.start_stream()?;
    let _ = ready.send(Ok(description));

    let mut bytes = VecDeque::new();
    let mut frames = Vec::new();
    let mut last_audio = Instant::now();
    while !stop.load(Ordering::Relaxed) {
        std::thread::sleep(POLL);
        // Everything that has arrived since the last look.
        let gone = || format!("{name} stopped (unplugged, or its settings changed)");
        while capture.get_next_packet_size().with_context(gone)? > Some(0) {
            capture
                .read_from_device_to_deque(&mut bytes)
                .with_context(gone)?;
        }

        let mut out = Vec::new();
        if bytes.is_empty() {
            // An output device that plays nothing delivers nothing at all.
            // The pipeline has to hear that silence, or a sentence would
            // not end until the next sound.
            let idle = last_audio.elapsed();
            if idle < SILENT_AFTER {
                continue;
            }
            let silent = (idle.as_secs_f64() * rate as f64) as usize;
            converter.push_silence(silent, &mut out)?;
        } else {
            frames.clear();
            frames.extend(
                bytes
                    .make_contiguous()
                    .chunks_exact(4)
                    .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])),
            );
            bytes.clear();
            converter.push(&frames, &mut out)?;
        }
        last_audio = Instant::now();
        // Full queue: the consumer is stalled, so this audio is dropped.
        if !out.is_empty() {
            let _ = chunks.try_send(out);
        }
    }
    let _ = client.stop_stream();
    Ok(())
}

/// What there is to listen to right now: each output device (for what it is
/// playing) and each input device, with the settings that select it.
pub fn choices() -> Result<Vec<AudioChoice>> {
    let devices = scan().context("cannot ask Windows for its audio devices")?;
    Ok(devices.choices())
}

/// The active audio endpoints, by endpoint id.
fn scan() -> Result<Devices> {
    com()?;
    let enumerator = DeviceEnumerator::new().context("is the Windows Audio service running?")?;
    let mut devices = Devices::default();
    for direction in [Direction::Render, Direction::Capture] {
        let (list, default) = match direction {
            Direction::Render => (&mut devices.outputs, &mut devices.default_output),
            Direction::Capture => (&mut devices.inputs, &mut devices.default_input),
        };
        for device in &enumerator.get_device_collection(direction)? {
            let device = device?;
            list.push((device.get_id()?, device.get_friendlyname()?));
        }
        // Without a device of this kind there is no default either.
        *default = enumerator
            .get_default_device(direction)
            .and_then(|device| device.get_id())
            .ok();
    }
    Ok(devices)
}
