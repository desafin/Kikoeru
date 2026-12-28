//! Live capture through PipeWire: whatever is playing on an output device
//! (its monitor), or a microphone.
//!
//! PipeWire converts to the pipeline's format for us, so the stream simply
//! asks for 16 kHz mono float.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use kikoeru_core::audio::{AudioChoice, AudioSource, SAMPLE_RATE, Stopper};
use kikoeru_core::config::EngineSpec;
use kikoeru_core::registry::BuildContext;
use pipewire as pw;
use pw::properties::properties;
use pw::spa;

use crate::capture::{Capture, Devices, Params};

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
        let description = match (params.capture, params.target()) {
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
    if let Some(target) = params.target() {
        props.insert(*pw::keys::TARGET_OBJECT, target);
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

/// How long to wait for PipeWire to describe its devices.
const SCAN_TIMEOUT: Duration = Duration::from_secs(2);

/// What there is to listen to right now: each output device (for what it is
/// playing) and each input device, with the settings that select it.
pub fn choices() -> Result<Vec<AudioChoice>> {
    let devices = scan().context("cannot ask PipeWire for its devices")?;
    Ok(devices.choices())
}

/// Connects to PipeWire just long enough to list its audio devices.
fn scan() -> Result<Devices> {
    pw::init();
    let mainloop = pw::main_loop::MainLoopRc::new(None)?;
    let context = pw::context::ContextRc::new(&mainloop, None)?;
    let core = context
        .connect_rc(None)
        .context("is the PipeWire service running?")?;
    let registry = core.get_registry_rc()?;

    let devices = Rc::new(RefCell::new(Devices::default()));
    // Bound objects, kept so that their events can still arrive.
    let bound = Rc::new(RefCell::new(Vec::new()));

    let _registry_listener = registry
        .add_listener_local()
        .global({
            let registry = registry.clone();
            let devices = devices.clone();
            let bound = bound.clone();
            move |global| {
                let Some(props) = global.props else { return };
                match &global.type_ {
                    pw::types::ObjectType::Node => {
                        let Some(node) = props.get("node.name") else {
                            return;
                        };
                        let name = props
                            .get("node.description")
                            .or_else(|| props.get("node.nick"))
                            .unwrap_or(node);
                        let device = (node.to_string(), name.to_string());
                        let mut devices = devices.borrow_mut();
                        match props.get("media.class") {
                            Some("Audio/Sink") => devices.outputs.push(device),
                            Some("Audio/Source" | "Audio/Source/Virtual") => {
                                devices.inputs.push(device);
                            }
                            Some("Audio/Duplex") => {
                                devices.outputs.push(device.clone());
                                devices.inputs.push(device);
                            }
                            _ => {}
                        }
                    }
                    // Where the session manager publishes the default devices.
                    pw::types::ObjectType::Metadata
                        if props.get("metadata.name") == Some("default") =>
                    {
                        let Ok(metadata) = registry.bind::<pw::metadata::Metadata, _>(global)
                        else {
                            return;
                        };
                        let listener = metadata
                            .add_listener_local()
                            .property({
                                let devices = devices.clone();
                                move |_, key, _, value| {
                                    let node = value.and_then(default_node);
                                    match key {
                                        Some("default.audio.sink") => {
                                            devices.borrow_mut().default_output = node;
                                        }
                                        Some("default.audio.source") => {
                                            devices.borrow_mut().default_input = node;
                                        }
                                        _ => {}
                                    }
                                    0
                                }
                            })
                            .register();
                        bound.borrow_mut().push((metadata, listener));
                    }
                    _ => {}
                }
            }
        })
        .register();

    let timed_out = Rc::new(Cell::new(false));
    let timer = mainloop.loop_().add_timer({
        let mainloop = mainloop.clone();
        let timed_out = timed_out.clone();
        move |_| {
            timed_out.set(true);
            mainloop.quit();
        }
    });
    timer
        .update_timer(Some(SCAN_TIMEOUT), None)
        .into_result()
        .map_err(|e| anyhow!("cannot set a timer: {e}"))?;

    // Two round trips: the first learns which objects exist and asks for the
    // defaults, the second brings that answer.
    for _ in 0..2 {
        let pending = core.sync(0)?;
        let _core_listener = core
            .add_listener_local()
            .done({
                let mainloop = mainloop.clone();
                move |id, seq| {
                    if id == pw::core::PW_ID_CORE && seq == pending {
                        mainloop.quit();
                    }
                }
            })
            .register();
        mainloop.run();
        if timed_out.get() {
            bail!("PipeWire did not answer");
        }
    }

    Ok(devices.take())
}

/// The node name in a default-device metadata value, `{"name":"..."}`.
fn default_node(value: &str) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(value).ok()?;
    Some(value.get("name")?.as_str()?.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_node_reads_the_metadata_value() {
        assert_eq!(
            default_node(r#"{"name":"alsa_output.analog-stereo"}"#).as_deref(),
            Some("alsa_output.analog-stereo")
        );
        assert_eq!(default_node("not json"), None);
        assert_eq!(default_node("{}"), None);
    }
}
