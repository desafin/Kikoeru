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
