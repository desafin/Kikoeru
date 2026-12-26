use std::collections::BTreeMap;
use std::sync::Arc;

use anyhow::Result;

/// Every stage after capture works on mono `f32` PCM at this rate.
/// Sources are responsible for downmixing and resampling to it.
pub const SAMPLE_RATE: u32 = 16_000;

pub fn samples_for_ms(ms: u32) -> usize {
    (SAMPLE_RATE as u64 * ms as u64 / 1000) as usize
}

/// A stream of audio to subtitle: system output, a microphone, a file.
pub trait AudioSource: Send {
    /// Human readable description, shown in status messages.
    fn describe(&self) -> String;

    /// Blocks until samples are available and returns how many were written.
    /// `Ok(0)` means the stream has ended.
    fn read(&mut self, buf: &mut [f32]) -> Result<usize>;

    /// A handle that ends the stream from another thread: a blocked or later
    /// `read` then returns `Ok(0)`.
    fn stopper(&self) -> Stopper;
}

/// Something an audio engine can listen to, for the user to pick from.
#[derive(Debug, Clone, PartialEq)]
pub struct AudioChoice {
    pub kind: AudioKind,
    /// The option that follows the system's default device, whichever that
    /// is when capture starts.
    pub system_default: bool,
    /// The device's name for people. For the default option: the device it
    /// currently stands for, or empty if unknown.
    pub name: String,
    /// The engine settings that select this choice, to lay over the
    /// configured ones (see `EngineSpec::with_settings`).
    pub settings: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioKind {
    /// What an output device is playing.
    Output,
    /// A microphone or other input device.
    Input,
}

#[derive(Clone)]
pub struct Stopper(Arc<dyn Fn() + Send + Sync>);

impl Stopper {
    pub fn new(f: impl Fn() + Send + Sync + 'static) -> Self {
        Self(Arc::new(f))
    }

    pub fn stop(&self) {
        (self.0)()
    }
}
