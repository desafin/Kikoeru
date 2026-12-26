//! Kikoeru: live translated subtitles for whatever the computer is playing.
//!
//! Without a subcommand the graphical overlay starts; `kikoeru run` does the
//! same work in the terminal.

use std::path::{Path, PathBuf};

use anyhow::Result;
use clap::{Parser, Subcommand};
use kikoeru::{cli, gui};
use kikoeru_core::config::{Config, DEFAULT_CONFIG, EngineSpec};
use kikoeru_engines::paths;

#[derive(Parser)]
#[command(
    version,
    about = "Live translated subtitles for whatever your computer is playing"
)]
struct Cli {
    /// Configuration file [default: ~/.config/kikoeru/config.toml]
    #[arg(long, global = true)]
    config: Option<PathBuf>,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Subtitle the system audio, or a WAV file, in the terminal
    Run {
        /// Profile to use instead of the configured default
        #[arg(short, long)]
        profile: Option<String>,
        /// Read this WAV file instead of capturing live audio
        #[arg(short, long)]
        input: Option<PathBuf>,
        /// With --input: play the file at normal speed, as live audio would arrive
        #[arg(long, requires = "input")]
        realtime: bool,
        /// Language being spoken (en, ja, ...) instead of detecting it
        #[arg(short, long)]
        language: Option<String>,
        /// Only transcribe; do not load a translator
        #[arg(long)]
        no_translate: bool,
        /// Do not write a session log
        #[arg(long)]
        no_log: bool,
    },
    /// List the profiles and models that are configured
    Profiles,
    /// Print the built-in configuration, as a starting point for your own
    DefaultConfig,
}

fn main() -> Result<()> {
    let args = Cli::parse();
    let config_path = args.config.unwrap_or_else(paths::config_file);
    match args.command {
        None => gui::run(config_path),
        Some(Command::DefaultConfig) => {
            print!("{DEFAULT_CONFIG}");
            Ok(())
        }
        Some(Command::Profiles) => {
            cli::list_profiles(&Config::load(Some(&config_path))?);
            Ok(())
        }
        Some(Command::Run {
            profile,
            input,
            realtime,
            language,
            no_translate,
            no_log,
        }) => {
            let mut config = Config::load(Some(&config_path))?;
            if let Some(language) = language {
                config.source_language = language;
            }
            if let Some(input) = input {
                config.audio = file_source(&input, realtime);
            }
            if no_log {
                config.log.enabled = false;
            }
            if no_translate {
                for profile in config.profiles.values_mut() {
                    profile.translator = None;
                }
            }
            let profile = profile.unwrap_or_else(|| config.profile.clone());
            cli::run(config, profile)
        }
    }
}

fn file_source(path: &Path, realtime: bool) -> EngineSpec {
    let mut params = toml::Table::new();
    params.insert("path".into(), path.to_string_lossy().into_owned().into());
    params.insert("realtime".into(), realtime.into());
    EngineSpec::new("file", params)
}
