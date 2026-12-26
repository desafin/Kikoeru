//! Speech recognition with whisper.cpp. Runs any GGML Whisper model: the
//! multilingual OpenAI ones as well as fine-tunes such as kotoba-whisper.

use std::sync::Once;

use anyhow::{Context, Result};
use kikoeru_core::audio::SAMPLE_RATE;
use kikoeru_core::config::EngineSpec;
use kikoeru_core::registry::BuildContext;
use kikoeru_core::stt::{SttEngine, SttOutput, SttRequest};
use serde::Deserialize;
use whisper_rs::{
    FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters, WhisperState,
};

/// whisper.cpp refuses clips shorter than a second; shorter ones are padded.
const MIN_SAMPLES: usize = SAMPLE_RATE as usize + SAMPLE_RATE as usize / 10;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Params {
    /// GGML model reference.
    model: String,
    /// Beams explored for final results. 1 is greedy decoding: fastest, and
    /// what interim results always use.
    #[serde(default = "default_beam_size")]
    beam_size: u32,
    /// Use the GPU when this build has a GPU backend.
    #[serde(default = "default_gpu")]
    gpu: bool,
    /// CPU threads. Default: half the logical cores, at most 8.
    threads: Option<u32>,
}

fn default_beam_size() -> u32 {
    1
}
fn default_gpu() -> bool {
    true
}

pub fn build(spec: &EngineSpec, ctx: &BuildContext<'_>) -> Result<Box<dyn SttEngine>> {
    let params: Params = spec.params()?;
    let path = ctx.model(&params.model)?;
    ctx.status(format!(
        "Loading recognizer {}",
        path.file_name().unwrap_or_default().to_string_lossy()
    ));

    // whisper.cpp logs to stderr on its own; route that through the hooks,
    // which discard it unless a logging backend is enabled.
    static QUIET: Once = Once::new();
    QUIET.call_once(whisper_rs::install_logging_hooks);

    let mut context_params = WhisperContextParameters::default();
    context_params.use_gpu(params.gpu);
    let context = WhisperContext::new_with_params(&path, context_params)
        .with_context(|| format!("cannot load {}", path.display()))?;
    let state = context
        .create_state()
        .context("cannot allocate recognizer state")?;

    let threads = params.threads.unwrap_or_else(|| {
        let logical = std::thread::available_parallelism().map_or(4, |n| n.get() as u32);
        (logical / 2).clamp(1, 8)
    });
    let mut whisper = Whisper {
        state,
        beam_size: params.beam_size.max(1),
        threads,
    };
    // The first run pays for one-time GPU setup. Spend that now, on silence,
    // rather than on the first utterance.
    whisper.transcribe(&SttRequest {
        audio: &[],
        language: Some("en"),
        prompt: None,
        partial: true,
    })?;
    Ok(Box::new(whisper))
}

pub struct Whisper {
    state: WhisperState,
    beam_size: u32,
    threads: u32,
}

impl SttEngine for Whisper {
    fn transcribe(&mut self, req: &SttRequest<'_>) -> Result<SttOutput> {
        let strategy = if req.partial || self.beam_size == 1 {
            SamplingStrategy::Greedy { best_of: 1 }
        } else {
            SamplingStrategy::BeamSearch {
                beam_size: self.beam_size as i32,
                patience: -1.0,
            }
        };
        let mut params = FullParams::new(strategy);
        params.set_n_threads(self.threads as i32);
        params.set_language(Some(req.language.unwrap_or("auto")));
        params.set_translate(false);
        // Each utterance stands alone: carrying text over invites repetition loops.
        params.set_no_context(true);
        params.set_no_timestamps(true);
        params.set_suppress_blank(true);
        params.set_suppress_nst(true);
        params.set_print_special(false);
        params.set_print_progress(false);
        params.set_print_realtime(false);
        params.set_print_timestamps(false);
        if req.partial {
            // No retries at higher temperatures: an interim result is replaced anyway.
            params.set_temperature_inc(0.0);
        }
        if let Some(prompt) = req.prompt {
            params.set_initial_prompt(prompt);
        }

        let padded;
        let audio = if req.audio.len() < MIN_SAMPLES {
            padded = [req.audio, &vec![0.0; MIN_SAMPLES - req.audio.len()]].concat();
            &padded
        } else {
            req.audio
        };
        self.state
            .full(params, audio)
            .context("whisper.cpp failed")?;

        let mut text = String::new();
        for segment in self.state.as_iter() {
            text.push_str(&segment.to_str_lossy()?);
        }
        let language =
            whisper_rs::get_lang_str(self.state.full_lang_id_from_state()).map(str::to_string);
        Ok(SttOutput {
            text: text.trim().to_string(),
            language,
        })
    }
}
