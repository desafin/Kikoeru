//! Live capture through PipeWire: whatever is playing on an output device
//! (its monitor), or a microphone.
//!
//! PipeWire converts to the pipeline's format for us, so the stream simply
//! asks for 16 kHz mono float.

use std::sync::mpsc::{self, Receiver, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use anyhow::{Context, Result, anyhow, bail};
use kikoeru_core::audio::{AudioSource, SAMPLE_RATE, Stopper};
use kikoeru_core::config::EngineSpec;
use kikoeru_core::registry::BuildContext;
use pipewire as pw;
use pw::properties::properties;
use pw::spa;
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Params {
    /// What to listen to.
    #[serde(default)]
    capture: Capture,
    /// Name or serial of the device node. Default: the system default device.
    target: Option<String>,
}

#[derive(Deserialize, Default, Clone, Copy, PartialEq)]
#[serde(rename_all = "lowercase")]
enum Capture {
    /// What an output device is playing.
    #[default]
    Output,
    /// A microphone or other input device.
    Input,
}

pub fn build(spec: &EngineSpec, _ctx: &BuildContext<'_>) -> Result<Box<dyn AudioSource>> {
    let params: Params = spec.params()?;
    Ok(Box::new(PipewireSource::open(params)?))
}

struct Quit;

pub struct PipewireSource {
    description: String,
    chunks: Receiver<Vec<f32>>,
    /// Samples received but not yet handed out.
    pending: Vec<f32>,
    pending_pos: usize,
    quit: pw::channel::Sender<Quit>,
    /// Why the stream ended, if it was not asked to.
    failure: Arc<Mutex<Option<String>>>,
    thread: Option<JoinHandle<()>>,
}

impl PipewireSource {
    fn open(params: Params) -> Result<Self> {
        let description = match (params.capture, &params.target) {
            (Capture::Output, None) => "system audio (default output)".to_string(),
            (Capture::Input, None) => "default input device".to_string(),
            (_, Some(target)) => format!("PipeWire node {target}"),
        };
        // A few seconds of slack; if the pipeline stalls longer, audio is dropped
        // rather than queued without bound.
        let (chunk_tx, chunks) = mpsc::sync_channel::<Vec<f32>>(256);
        let (quit, quit_rx) = pw::channel::channel::<Quit>();
        let (ready_tx, ready_rx) = mpsc::channel::<Result<()>>();
        let failure = Arc::new(Mutex::new(None));

        let thread = std::thread::Builder::new()
            .name("kikoeru-pipewire".into())
            .spawn({
                let failure = failure.clone();
                move || {
                    if let Err(e) = run_stream(&params, chunk_tx, quit_rx, &ready_tx, failure) {
                        let _ = ready_tx.send(Err(e));
                    }
                }
            })?;
        ready_rx
            .recv()
            .context("the PipeWire thread ended unexpectedly")?
            .context("cannot capture audio through PipeWire")?;

        Ok(Self {
            description,
            chunks,
            pending: Vec::new(),
            pending_pos: 0,
            quit,
            failure,
            thread: Some(thread),
        })
    }
}

impl AudioSource for PipewireSource {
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
                // The stream thread is gone: stopped, or failed.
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
        let quit = self.quit.clone();
        Stopper::new(move || {
            let _ = quit.send(Quit);
        })
    }
}

impl Drop for PipewireSource {
    fn drop(&mut self) {
        let _ = self.quit.send(Quit);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Owns the PipeWire connection and runs its loop until asked to quit.
/// Reports through `ready` once the stream is set up.
fn run_stream(
    params: &Params,
    chunks: SyncSender<Vec<f32>>,
    quit: pw::channel::Receiver<Quit>,
    ready: &mpsc::Sender<Result<()>>,
    failure: Arc<Mutex<Option<String>>>,
) -> Result<()> {
    pw::init();
    let mainloop = pw::main_loop::MainLoopRc::new(None)?;
    let context = pw::context::ContextRc::new(&mainloop, None)?;
    let core = context
        .connect_rc(None)
        .context("is the PipeWire service running?")?;

    let _quit = quit.attach(mainloop.loop_(), {
        let mainloop = mainloop.clone();
        move |_| mainloop.quit()
    });

    let mut props = properties! {
        *pw::keys::MEDIA_TYPE => "Audio",
        *pw::keys::MEDIA_CATEGORY => "Capture",
        *pw::keys::MEDIA_ROLE => "Music",
        *pw::keys::NODE_NAME => "kikoeru",
        *pw::keys::NODE_DESCRIPTION => "Kikoeru subtitles",
        // Latency does not matter at this scale; fewer wakeups do.
        *pw::keys::NODE_LATENCY => "800/16000",
    };
    if params.capture == Capture::Output {
        props.insert(*pw::keys::STREAM_CAPTURE_SINK, "true");
    }
    if let Some(target) = &params.target {
        props.insert(*pw::keys::TARGET_OBJECT, target.as_str());
    }

    let stream = pw::stream::StreamBox::new(&core, "kikoeru-capture", props)?;
    let _listener = stream
        .add_local_listener_with_user_data(())
        .state_changed({
            let mainloop = mainloop.clone();
            move |_, _, _, state| {
                if let pw::stream::StreamState::Error(reason) = state {
                    *failure.lock().unwrap() = Some(format!("PipeWire stream failed: {reason}"));
                    mainloop.quit();
                }
            }
        })
        .process(move |stream, _| {
            let Some(mut buffer) = stream.dequeue_buffer() else {
                return;
            };
            let Some(data) = buffer.datas_mut().first_mut() else {
                return;
            };
            let (offset, size) = (data.chunk().offset() as usize, data.chunk().size() as usize);
            let Some(bytes) = data
                .data()
                .and_then(|bytes| bytes.get(offset..offset + size))
            else {
                return;
            };
            let samples: Vec<f32> = bytes
                .chunks_exact(4)
                .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
                .collect();
            // Full queue: the consumer is stalled, so this audio is dropped.
            let _ = chunks.try_send(samples);
        })
        .register()?;

    let mut format = spa::param::audio::AudioInfoRaw::new();
    format.set_format(spa::param::audio::AudioFormat::F32LE);
    format.set_rate(SAMPLE_RATE);
    format.set_channels(1);
    // Explicitly mono, so stereo sources are mixed down rather than truncated.
    let mut position = [0; spa::sys::SPA_AUDIO_MAX_CHANNELS as usize];
    position[0] = spa::sys::SPA_AUDIO_CHANNEL_MONO;
    format.set_position(position);
    let format = spa::pod::serialize::PodSerializer::serialize(
        std::io::Cursor::new(Vec::new()),
        &spa::pod::Value::Object(spa::pod::Object {
            type_: spa::utils::SpaTypes::ObjectParamFormat.as_raw(),
            id: spa::param::ParamType::EnumFormat.as_raw(),
            properties: format.into(),
        }),
    )
    .map_err(|e| anyhow!("cannot describe the audio format: {e:?}"))?
    .0
    .into_inner();
    let Some(format) = spa::pod::Pod::from_bytes(&format) else {
        bail!("cannot describe the audio format");
    };

    stream.connect(
        spa::utils::Direction::Input,
        None,
        pw::stream::StreamFlags::AUTOCONNECT | pw::stream::StreamFlags::MAP_BUFFERS,
        &mut [format],
    )?;

    let _ = ready.send(Ok(()));
    mainloop.run();
    Ok(())
}
