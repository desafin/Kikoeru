//! Configuration: a catalog of named engines plus profiles that pick from it.
//!
//! The built-in defaults ([`DEFAULT_CONFIG`]) and the user's file are merged
//! table by table, so a user file only states what it changes or adds:
//! a new `[stt.<name>]` or `[translator.<name>]` entry makes a model available,
//! and a `[profiles.<name>]` entry combines one of each with timing settings.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::Deserialize;
use serde::de::DeserializeOwned;

use crate::filter::FilterConfig;
use crate::segmenter::SegmenterConfig;
use crate::translate::GlossaryEntry;

pub const DEFAULT_CONFIG: &str = include_str!("default_config.toml");

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// Profile used when none is chosen explicitly.
    pub profile: String,
    /// ISO 639-1 code of the speech, or "auto" to detect it per utterance.
    pub source_language: String,
    pub target_language: String,
    pub audio: EngineSpec,
    pub vad: EngineSpec,
    pub stt: BTreeMap<String, EngineSpec>,
    pub translator: BTreeMap<String, EngineSpec>,
    pub profiles: BTreeMap<String, Profile>,
    #[serde(default)]
    pub glossary: BTreeMap<String, String>,
    #[serde(default)]
    pub filter: FilterConfig,
    #[serde(default)]
    pub log: LogConfig,
}

/// Selects an engine by name and carries its settings. Core does not interpret
/// the settings: each engine parses them into its own type with
/// [`EngineSpec::params`], so new engines need no change here.
#[derive(Debug, Clone, Deserialize)]
pub struct EngineSpec {
    pub engine: String,
    #[serde(flatten)]
    params: toml::Table,
}

impl EngineSpec {
    pub fn new(engine: &str, params: toml::Table) -> Self {
        Self {
            engine: engine.to_string(),
            params,
        }
    }

    /// The same engine with `settings` replacing or adding to its own.
    pub fn with_settings(&self, settings: &BTreeMap<String, String>) -> Self {
        let mut params = self.params.clone();
        for (key, value) in settings {
            params.insert(key.clone(), value.clone().into());
        }
        Self {
            engine: self.engine.clone(),
            params,
        }
    }

    /// Whether the configuration sets anything beyond the engine's name.
    pub fn has_settings(&self) -> bool {
        !self.params.is_empty()
    }

    pub fn params<T: DeserializeOwned>(&self) -> Result<T> {
        toml::Value::Table(self.params.clone())
            .try_into()
            .with_context(|| format!("invalid settings for engine \"{}\"", self.engine))
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    #[serde(default)]
    pub description: String,
    /// Name of an `[stt.*]` entry.
    pub stt: String,
    /// Name of a `[translator.*]` entry. Without one, only transcripts are produced.
    pub translator: Option<String>,
    /// How many previous sentences the translator sees as context.
    #[serde(default)]
    pub context_sentences: usize,
    #[serde(default)]
    pub segmenter: SegmenterConfig,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LogConfig {
    pub enabled: bool,
    /// Directory for session logs. Unset: the front end's default location.
    pub dir: Option<PathBuf>,
    /// Write the original text above each translation.
    pub include_source: bool,
}

impl Default for LogConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            dir: None,
            include_source: true,
        }
    }
}

/// A profile with its engine references looked up.
#[derive(Debug, Clone)]
pub struct ResolvedProfile<'a> {
    pub name: &'a str,
    pub profile: &'a Profile,
    pub stt: &'a EngineSpec,
    pub translator: Option<&'a EngineSpec>,
}

impl Config {
    /// Loads the built-in defaults, overlaid with `user_file` if it exists.
    pub fn load(user_file: Option<&Path>) -> Result<Self> {
        let user = match user_file {
            Some(path) if path.exists() => Some(
                std::fs::read_to_string(path)
                    .with_context(|| format!("cannot read {}", path.display()))?,
            ),
            _ => None,
        };
        Self::from_layers(DEFAULT_CONFIG, user.as_deref()).with_context(|| match user_file {
            Some(path) => format!("invalid configuration ({})", path.display()),
            None => "invalid configuration".to_string(),
        })
    }

    pub fn from_layers(defaults: &str, overlay: Option<&str>) -> Result<Self> {
        let mut table: toml::Table = toml::from_str(defaults).context("built-in defaults")?;
        if let Some(overlay) = overlay {
            merge(&mut table, toml::from_str(overlay)?);
        }
        let config: Config = toml::Value::Table(table).try_into()?;
        for name in config.profiles.keys() {
            config.resolve(name)?;
        }
        config.resolve(&config.profile)?;
        Ok(config)
    }

    pub fn resolve<'a>(&'a self, profile: &str) -> Result<ResolvedProfile<'a>> {
        let Some((name, found)) = self.profiles.get_key_value(profile) else {
            bail!(
                "unknown profile \"{profile}\" (available: {})",
                names(&self.profiles)
            );
        };
        let Some(stt) = self.stt.get(&found.stt) else {
            bail!(
                "profile \"{profile}\" uses stt \"{}\", which is not defined (available: {})",
                found.stt,
                names(&self.stt)
            );
        };
        let translator = match &found.translator {
            None => None,
            Some(wanted) => match self.translator.get(wanted) {
                Some(spec) => Some(spec),
                None => bail!(
                    "profile \"{profile}\" uses translator \"{wanted}\", which is not defined \
                     (available: {})",
                    names(&self.translator)
                ),
            },
        };
        Ok(ResolvedProfile {
            name,
            profile: found,
            stt,
            translator,
        })
    }

    /// `None` when the language is to be detected.
    pub fn source_language(&self) -> Option<&str> {
        (self.source_language != "auto").then_some(self.source_language.as_str())
    }

    pub fn glossary(&self) -> Vec<GlossaryEntry> {
        self.glossary
            .iter()
            .map(|(source, target)| GlossaryEntry {
                source: source.clone(),
                target: target.clone(),
            })
            .collect()
    }
}

fn names<T>(map: &BTreeMap<String, T>) -> String {
    map.keys()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join(", ")
}

/// Overlays `over` on `base`: tables merge recursively, anything else replaces.
fn merge(base: &mut toml::Table, over: toml::Table) {
    for (key, value) in over {
        match (base.get_mut(&key), value) {
            (Some(toml::Value::Table(existing)), toml::Value::Table(incoming)) => {
                merge(existing, incoming)
            }
            (_, value) => {
                base.insert(key, value);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn built_in_defaults_are_valid() {
        let config = Config::from_layers(DEFAULT_CONFIG, None).unwrap();
        for name in ["fast", "quality"] {
            let resolved = config.resolve(name).unwrap();
            assert!(resolved.translator.is_some(), "{name} must translate");
        }
        let fast = &config.profiles["fast"].segmenter;
        let quality = &config.profiles["quality"].segmenter;
        assert!(fast.min_silence_ms < quality.min_silence_ms);
        assert!(fast.max_utterance_ms < quality.max_utterance_ms);
    }

    #[test]
    fn user_file_adds_models_and_overrides_single_keys() {
        let overlay = r#"
            profile = "mine"
            source_language = "ja"

            [translator.local-server]
            engine = "openai-compat"
            base_url = "http://127.0.0.1:1234/v1"
            model = "some-model"

            [profiles.mine]
            stt = "whisper-turbo"
            translator = "local-server"

            [profiles.fast.segmenter]
            min_silence_ms = 123

            [glossary]
            "quantization" = "양자화"
        "#;
        let config = Config::from_layers(DEFAULT_CONFIG, Some(overlay)).unwrap();
        assert_eq!(config.profile, "mine");
        assert_eq!(config.source_language(), Some("ja"));
        let mine = config.resolve("mine").unwrap();
        assert_eq!(mine.translator.unwrap().engine, "openai-compat");
        // One key changed; the rest of the built-in profile is intact.
        let fast = &config.profiles["fast"];
        assert_eq!(fast.segmenter.min_silence_ms, 123);
        assert!(fast.segmenter.partial_interval_ms > 0);
        assert_eq!(config.glossary()[0].target, "양자화");
    }

    #[test]
    fn engine_settings_are_typed_by_the_engine() {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Params {
            base_url: String,
            model: String,
        }
        let spec: EngineSpec =
            toml::from_str("engine = \"openai-compat\"\nbase_url = \"http://x/v1\"\nmodel = \"m\"")
                .unwrap();
        let params: Params = spec.params().unwrap();
        assert_eq!(
            (params.base_url.as_str(), params.model.as_str()),
            ("http://x/v1", "m")
        );

        let typo: EngineSpec =
            toml::from_str("engine = \"openai-compat\"\nbase_ur = \"x\"\nmodel = \"m\"").unwrap();
        assert!(typo.params::<Params>().is_err());
    }

    #[test]
    fn dangling_references_are_reported() {
        let overlay = "[profiles.broken]\nstt = \"nope\"";
        let err = Config::from_layers(DEFAULT_CONFIG, Some(overlay)).unwrap_err();
        assert!(format!("{err:#}").contains("nope"), "{err:#}");
    }
}
