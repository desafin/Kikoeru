//! Concrete engines for the Kikoeru pipeline.
//!
//! Each module implements one stage trait from `kikoeru-core` and is wired to
//! an engine name in [`registry`]. Heavy native dependencies sit behind cargo
//! features, so a build only pays for the engines it includes.

#[cfg(any(
    all(feature = "pipewire", target_os = "linux"),
    all(feature = "wasapi", windows)
))]
mod capture;
pub mod chat;
pub mod downmix;
pub mod llama_server;
pub mod models;
pub mod paths;
#[cfg(all(feature = "pipewire", target_os = "linux"))]
pub mod pipewire;
#[cfg(feature = "silero")]
pub mod silero;
#[cfg(all(feature = "wasapi", windows))]
pub mod wasapi;
pub mod wav;
#[cfg(feature = "whisper")]
pub mod whisper;

use kikoeru_core::registry::Registry;
use kikoeru_core::vad::{EnergyVad, Vad};

/// A registry with every engine compiled into this build.
pub fn registry() -> Registry {
    let mut registry = Registry::default();

    registry.audio.register("file", wav::build);
    // "system" is the sound of this computer, however the platform reaches it:
    // PipeWire on Linux, WASAPI on Windows. Both take the same settings.
    #[cfg(all(feature = "pipewire", target_os = "linux"))]
    for name in ["system", "pipewire"] {
        registry.audio.register(name, pipewire::build);
        registry.register_audio_choices(name, pipewire::choices);
    }
    #[cfg(all(feature = "wasapi", windows))]
    for name in ["system", "wasapi"] {
        registry.audio.register(name, wasapi::build);
        registry.register_audio_choices(name, wasapi::choices);
    }

    registry.vad.register("energy", |_, _| {
        Ok(Box::new(EnergyVad::new(0.02)) as Box<dyn Vad>)
    });
    #[cfg(feature = "silero")]
    registry.vad.register("silero", silero::build);

    #[cfg(feature = "whisper")]
    registry.stt.register("whisper-cpp", whisper::build);

    registry.translator.register("openai-compat", chat::build);
    registry
        .translator
        .register("llama-server", llama_server::build);

    registry
}
