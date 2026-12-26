use anyhow::Result;

/// Voice activity detector: scores fixed-size frames of 16 kHz mono audio.
pub trait Vad: Send {
    /// Number of samples `speech_prob` expects per call.
    fn frame_len(&self) -> usize;

    /// Probability (0..=1) that the frame contains speech. Stateful: frames
    /// must be fed in stream order.
    fn speech_prob(&mut self, frame: &[f32]) -> Result<f32>;
}

/// Loudness gate. Needs no model, but cannot tell speech from music, so it is
/// only suitable for tests and clean microphone input.
pub struct EnergyVad {
    threshold_rms: f32,
}

impl EnergyVad {
    pub fn new(threshold_rms: f32) -> Self {
        Self { threshold_rms }
    }
}

impl Vad for EnergyVad {
    fn frame_len(&self) -> usize {
        480
    }

    fn speech_prob(&mut self, frame: &[f32]) -> Result<f32> {
        let energy = frame.iter().map(|s| s * s).sum::<f32>() / frame.len().max(1) as f32;
        Ok(if energy.sqrt() >= self.threshold_rms {
            1.0
        } else {
            0.0
        })
    }
}
