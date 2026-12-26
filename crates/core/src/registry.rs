//! The extension point: engine names used in configuration map to factories.
//!
//! Adding a backend means implementing one of the four stage traits and
//! registering a factory under a new name. Nothing else in the pipeline or
//! the front ends changes.

use std::collections::BTreeMap;
use std::path::PathBuf;

use anyhow::{Context, Result, bail};

use crate::audio::{AudioChoice, AudioSource};
use crate::config::EngineSpec;
use crate::stt::SttEngine;
use crate::translate::Translator;
use crate::vad::Vad;

/// Turns a model reference from configuration into a local file, fetching it
/// if needed.
pub trait ModelResolver {
    fn resolve(&self, reference: &str, status: &dyn Fn(String)) -> Result<PathBuf>;
}

/// What factories get besides their own settings.
pub struct BuildContext<'a> {
    pub models: &'a dyn ModelResolver,
    /// Reports slow steps (downloads, model loading) to the user.
    pub status: &'a dyn Fn(String),
}

impl BuildContext<'_> {
    pub fn model(&self, reference: &str) -> Result<PathBuf> {
        self.models.resolve(reference, self.status)
    }

    pub fn status(&self, message: impl Into<String>) {
        (self.status)(message.into())
    }
}

pub type Factory<T> = Box<dyn Fn(&EngineSpec, &BuildContext<'_>) -> Result<T> + Send + Sync>;

/// The factories for one pipeline stage.
pub struct Stage<T> {
    kind: &'static str,
    factories: BTreeMap<String, Factory<T>>,
}

impl<T> Stage<T> {
    fn new(kind: &'static str) -> Self {
        Self {
            kind,
            factories: BTreeMap::new(),
        }
    }

    pub fn register(
        &mut self,
        engine: &str,
        factory: impl Fn(&EngineSpec, &BuildContext<'_>) -> Result<T> + Send + Sync + 'static,
    ) {
        self.factories.insert(engine.to_string(), Box::new(factory));
    }

    pub fn engines(&self) -> impl Iterator<Item = &str> {
        self.factories.keys().map(String::as_str)
    }

    pub fn build(&self, spec: &EngineSpec, ctx: &BuildContext<'_>) -> Result<T> {
        let Some(factory) = self.factories.get(&spec.engine) else {
            bail!(
                "no {} engine named \"{}\" in this build (available: {})",
                self.kind,
                spec.engine,
                self.engines().collect::<Vec<_>>().join(", ")
            );
        };
        factory(spec, ctx)
            .with_context(|| format!("cannot start {} engine \"{}\"", self.kind, spec.engine))
    }
}

type ChoiceLister = Box<dyn Fn() -> Result<Vec<AudioChoice>> + Send + Sync>;

pub struct Registry {
    pub audio: Stage<Box<dyn AudioSource>>,
    /// Audio engines that can enumerate what there is to listen to.
    audio_choices: BTreeMap<String, ChoiceLister>,
    pub vad: Stage<Box<dyn Vad>>,
    pub stt: Stage<Box<dyn SttEngine>>,
    pub translator: Stage<Box<dyn Translator>>,
}

impl Default for Registry {
    fn default() -> Self {
        Self {
            audio: Stage::new("audio"),
            audio_choices: BTreeMap::new(),
            vad: Stage::new("vad"),
            stt: Stage::new("stt"),
            translator: Stage::new("translator"),
        }
    }
}

impl Registry {
    pub fn register_audio_choices(
        &mut self,
        engine: &str,
        lister: impl Fn() -> Result<Vec<AudioChoice>> + Send + Sync + 'static,
    ) {
        self.audio_choices
            .insert(engine.to_string(), Box::new(lister));
    }

    /// What the audio engine can listen to right now. `None` if the engine
    /// has nothing to choose from (a file, say).
    pub fn audio_choices(&self, engine: &str) -> Option<Result<Vec<AudioChoice>>> {
        self.audio_choices.get(engine).map(|lister| lister())
    }
}
