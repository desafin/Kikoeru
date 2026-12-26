//! Silero VAD: a small neural voice detector that, unlike a loudness gate,
//! keeps music and noise out of the recognizer.

use anyhow::{Context, Result};
use kikoeru_core::audio::SAMPLE_RATE;
use kikoeru_core::config::EngineSpec;
use kikoeru_core::registry::BuildContext;
use kikoeru_core::vad::Vad;
use ort::session::Session;
use ort::value::Tensor;
use serde::Deserialize;

/// Samples scored per call at 16 kHz (32 ms).
const FRAME: usize = 512;
/// Samples of the previous frame the model expects in front of each frame.
const CONTEXT: usize = 64;
const STATE_SHAPE: [usize; 3] = [2, 1, 128];

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Params {
    /// Reference to the Silero VAD ONNX model (v5 or later).
    model: String,
}

pub fn build(spec: &EngineSpec, ctx: &BuildContext<'_>) -> Result<Box<dyn Vad>> {
    let params: Params = spec.params()?;
    let path = ctx.model(&params.model)?;
    let environment = ort::init().with_name("kikoeru").build()?;
    let session = Session::builder(&environment)
        .and_then(|builder| Ok(builder.with_intra_threads(1)?))
        .and_then(|mut builder| builder.commit_from_file(&path))
        .with_context(|| format!("cannot load {}", path.display()))?;
    Ok(Box::new(Silero {
        session,
        state: vec![0.0; STATE_SHAPE.iter().product()],
        context: vec![0.0; CONTEXT],
    }))
}

pub struct Silero {
    session: Session,
    /// Recurrent state carried from frame to frame.
    state: Vec<f32>,
    context: Vec<f32>,
}

impl Vad for Silero {
    fn frame_len(&self) -> usize {
        FRAME
    }

    fn speech_prob(&mut self, frame: &[f32]) -> Result<f32> {
        let mut input = Vec::with_capacity(CONTEXT + FRAME);
        input.extend_from_slice(&self.context);
        input.extend_from_slice(frame);
        self.context.copy_from_slice(&frame[FRAME - CONTEXT..]);

        let outputs = self.session.run(ort::inputs![
            "input" => Tensor::from_array(([1, CONTEXT + FRAME], input))?,
            "state" => Tensor::from_array((STATE_SHAPE, std::mem::take(&mut self.state)))?,
            "sr" => Tensor::from_array(([0usize; 0], vec![SAMPLE_RATE as i64]))?,
        ])?;
        let (_, state) = outputs["stateN"].try_extract_tensor::<f32>()?;
        self.state = state.to_vec();
        let (_, prob) = outputs["output"].try_extract_tensor::<f32>()?;
        prob.first()
            .copied()
            .context("the VAD model returned no score")
    }
}
