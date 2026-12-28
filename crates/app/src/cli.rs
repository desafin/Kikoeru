//! Terminal front end: subtitles as lines of text.

use std::collections::HashMap;
use std::io::{IsTerminal, Write};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use kikoeru_core::audio::AudioKind;
use kikoeru_core::config::Config;
use kikoeru_core::event::Event;

use crate::session::{Session, Update};

/// Runs a session until the audio ends or Ctrl-C is pressed.
pub fn run(config: Config, profile: String) -> Result<()> {
    #[cfg(windows)]
    crate::console::enable_escape_sequences();
    let session = Session::start(config, profile.clone(), || {});
    ctrlc::set_handler(session.stopper()).context("cannot install the Ctrl-C handler")?;

    let mut console = Console::new();
    for update in session.updates() {
        match update {
            Update::Loading(message) => eprintln!("{}", dim(&message)),
            Update::Listening { source, log } => {
                eprintln!(
                    "{}",
                    dim(&format!("Listening to {source} (profile: {profile})"))
                );
                if let Some(log) = log {
                    eprintln!("{}", dim(&format!("Log: {}", log.display())));
                }
            }
            Update::Pipeline(event) => console.show(&event),
            Update::Ended(None) => break,
            Update::Ended(Some(reason)) => bail!(reason),
        }
    }
    console.summary();
    Ok(())
}

pub fn list_profiles(config: &Config) {
    for (name, profile) in &config.profiles {
        let marker = if *name == config.profile { "*" } else { " " };
        println!("{marker} {name}: {}", profile.description);
        println!("      stt: {}", profile.stt);
        println!(
            "      translator: {}",
            profile.translator.as_deref().unwrap_or("(none)")
        );
    }
    let names = |keys: Vec<&String>| keys.into_iter().cloned().collect::<Vec<_>>().join(", ");
    println!("\nstt models: {}", names(config.stt.keys().collect()));
    println!("translators: {}", names(config.translator.keys().collect()));
}

/// Prints what the configured audio engine can listen to, and the settings
/// that select each.
pub fn list_devices(config: &Config) -> Result<()> {
    let engine = &config.audio.engine;
    let Some(choices) = kikoeru_engines::registry().audio_choices(engine) else {
        println!("The \"{engine}\" audio engine has no devices to choose from.");
        return Ok(());
    };
    for choice in choices? {
        let kind = match choice.kind {
            AudioKind::Output => "output",
            AudioKind::Input => "input ",
        };
        let name = match (choice.system_default, choice.name.is_empty()) {
            (true, true) => "system default".to_string(),
            (true, false) => format!("system default (now: {})", choice.name),
            (false, _) => choice.name,
        };
        let settings: Vec<_> = choice
            .settings
            .iter()
            .map(|(key, value)| format!("{key} = \"{value}\""))
            .collect();
        println!("{kind}  {name}\n        [audio] {}", settings.join(", "));
    }
    Ok(())
}

/// Renders events as lines of text. Interim text is drawn on a line of its own
/// that the next output overwrites.
struct Console {
    interactive: bool,
    interim_shown: bool,
    /// Time stamps of transcripts still waiting for their translation, which
    /// can arrive several lines later.
    stamps: HashMap<u64, String>,
    utterances: u32,
    stt_time: Duration,
    translations: u32,
    translate_time: Duration,
}

impl Console {
    fn new() -> Self {
        Self {
            interactive: std::io::stdout().is_terminal(),
            interim_shown: false,
            stamps: HashMap::new(),
            utterances: 0,
            stt_time: Duration::ZERO,
            translations: 0,
            translate_time: Duration::ZERO,
        }
    }

    fn show(&mut self, event: &Event) {
        match event {
            Event::Error(message) => self.line(&format!("error: {message}")),
            Event::Partial { text, .. } => self.interim(text),
            Event::TranslationDelta { text, .. } => self.interim(text),
            Event::Discarded { .. } => self.clear_interim(),
            Event::Transcript(t) => {
                self.utterances += 1;
                self.stt_time += t.stt_time;
                let offset = t.start.as_secs();
                let stamp = format!("[{:02}:{:02}]", offset / 60, offset % 60);
                let language = t.language.as_deref().unwrap_or("??");
                self.line(&format!(
                    "{} {}",
                    dim(&format!("{stamp} ({language})")),
                    t.text
                ));
                if t.will_translate {
                    self.stamps.insert(t.id, stamp);
                }
            }
            Event::Translation(t) => {
                self.translations += 1;
                self.translate_time += t.translate_time;
                let stamp = self.stamps.remove(&t.id).unwrap_or_default();
                self.line(&format!("{}    → {}", dim(&stamp), t.text));
            }
            Event::Finished => self.clear_interim(),
            Event::Level(_) => {}
        }
    }

    fn line(&mut self, text: &str) {
        self.clear_interim();
        println!("{text}");
    }

    fn interim(&mut self, text: &str) {
        if !self.interactive {
            return;
        }
        // Keep to one terminal row so it can be erased: show the most recent part.
        let tail: String = {
            let chars: Vec<char> = text.chars().collect();
            chars[chars.len().saturating_sub(36)..].iter().collect()
        };
        print!("\r\x1b[2K{}", dim(&format!("        … {tail}")));
        let _ = std::io::stdout().flush();
        self.interim_shown = true;
    }

    fn clear_interim(&mut self) {
        if self.interim_shown {
            print!("\r\x1b[2K");
            let _ = std::io::stdout().flush();
            self.interim_shown = false;
        }
    }

    fn summary(&self) {
        let average = |total: Duration, count: u32| match count {
            0 => "-".to_string(),
            n => format!("{:.2} s", total.as_secs_f32() / n as f32),
        };
        eprintln!(
            "{}",
            dim(&format!(
                "{} utterances; average recognition {}, translation {}",
                self.utterances,
                average(self.stt_time, self.utterances),
                average(self.translate_time, self.translations),
            ))
        );
    }
}

fn dim(text: &str) -> String {
    if std::io::stderr().is_terminal() {
        format!("\x1b[2m{text}\x1b[0m")
    } else {
        text.to_string()
    }
}
