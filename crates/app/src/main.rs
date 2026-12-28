//! Kikoeru: live translated subtitles for whatever the computer is playing.
//!
//! Without a subcommand the graphical overlay starts; `kikoeru run` does the
//! same work in the terminal.

use std::path::{Path, PathBuf};

use anyhow::Result;
use clap::{Parser, Subcommand};
use kikoeru::{cli, gui, remote};
use kikoeru_core::config::{Config, DEFAULT_CONFIG, EngineSpec};
use kikoeru_engines::paths;

#[derive(Parser)]
#[command(
    version,
    about = "Live translated subtitles for whatever your computer is playing"
)]
struct Cli {
    /// Configuration file [default: ~/.config/kikoeru/config.toml, on Windows
    /// %APPDATA%\kikoeru\config.toml]
    #[arg(long, global = true)]
    config: Option<PathBuf>,
    /// Begin listening as soon as the window opens
    #[arg(long)]
    start: bool,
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
    /// List the audio devices that can be listened to
    Devices,
    /// Control the window that is already running
    Remote {
        #[command(subcommand)]
        command: Remote,
    },
    /// Print the built-in configuration, as a starting point for your own
    DefaultConfig,
}

#[derive(Subcommand)]
enum Remote {
    /// Show what the program is doing
    Status,
    /// Begin listening
    Start,
    /// Stop listening
    Stop,
    /// Save a picture of each window and print the files' paths
    Screenshot {
        /// Directory to save into [default: screenshots/ beside the session logs]
        dir: Option<PathBuf>,
    },
    /// Close the program
    Quit,
}

fn main() -> Result<()> {
    let args = Cli::parse();
    let config_path = args.config.unwrap_or_else(paths::config_file);
    match args.command {
        None => {
            #[cfg(windows)]
            let from_desktop = kikoeru::console::leave_if_own();
            let outcome = gui::run(config_path, args.start);
            #[cfg(windows)]
            if let (true, Err(e)) = (from_desktop, &outcome) {
                kikoeru::console::show_error(&format!("{e:#}"));
            }
            outcome
        }
        Some(Command::Devices) => cli::list_devices(&Config::load(Some(&config_path))?),
        Some(Command::Remote { command }) => {
            let command = match command {
                Remote::Status => remote::Command::Status,
                Remote::Start => remote::Command::Start,
                Remote::Stop => remote::Command::Stop,
                Remote::Screenshot { dir } => {
                    // The window may have another working directory.
                    let dir = dir.map(std::path::absolute).transpose()?;
                    remote::Command::Screenshot(dir)
                }
                Remote::Quit => remote::Command::Quit,
            };
            let answer = remote::send(&command)?;
            if !answer.is_empty() {
                println!("{answer}");
            }
            Ok(())
        }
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
