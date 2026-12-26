//! Consumers of pipeline [`Event`]s that persist them.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use chrono::{DateTime, Local};

use crate::event::{Event, Transcript};

/// Plain-text session log:
///
/// ```text
/// [21:30:05] こんにちは、今日はローカルLLMの話をします。
///            안녕하세요, 오늘은 로컬 LLM 이야기를 하겠습니다.
/// ```
///
/// Each entry is flushed as soon as it is complete, so the file can be read
/// while the session is running.
pub struct TxtLog {
    out: BufWriter<File>,
    path: PathBuf,
    include_source: bool,
    /// Transcripts whose translation has not arrived yet.
    awaiting: BTreeMap<u64, Transcript>,
}

impl TxtLog {
    /// Creates `kikoeru_<date>_<time>.txt` in `dir`.
    pub fn create(dir: &Path, started: DateTime<Local>, include_source: bool) -> Result<Self> {
        std::fs::create_dir_all(dir)
            .with_context(|| format!("cannot create log directory {}", dir.display()))?;
        let path = dir.join(format!(
            "kikoeru_{}.txt",
            started.format("%Y-%m-%d_%H-%M-%S")
        ));
        let file = File::create(&path)
            .with_context(|| format!("cannot create log file {}", path.display()))?;
        Ok(Self {
            out: BufWriter::new(file),
            path,
            include_source,
            awaiting: BTreeMap::new(),
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn handle(&mut self, event: &Event) -> Result<()> {
        match event {
            Event::Transcript(t) if t.will_translate => {
                self.awaiting.insert(t.id, t.clone());
            }
            Event::Transcript(t) => self.write_entry(t, None)?,
            Event::Translation(translation) => {
                if let Some(transcript) = self.awaiting.remove(&translation.id) {
                    self.write_entry(&transcript, Some(&translation.text))?;
                }
            }
            Event::Finished => {
                // Translations that never came (errors, early stop): keep the source text.
                for (_, transcript) in std::mem::take(&mut self.awaiting) {
                    self.write_entry(&transcript, None)?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn write_entry(&mut self, transcript: &Transcript, translation: Option<&str>) -> Result<()> {
        let stamp = transcript.at.format("[%H:%M:%S]").to_string();
        let indent = " ".repeat(stamp.len());
        match translation {
            Some(translation) if self.include_source => {
                writeln!(self.out, "{stamp} {}", transcript.text)?;
                writeln!(self.out, "{indent} {translation}")?;
            }
            Some(translation) => writeln!(self.out, "{stamp} {translation}")?,
            None => writeln!(self.out, "{stamp} {}", transcript.text)?,
        }
        self.out
            .flush()
            .with_context(|| format!("cannot write {}", self.path.display()))
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::event::Translation;

    fn transcript(id: u64, text: &str, will_translate: bool) -> Event {
        Event::Transcript(Transcript {
            id,
            at: Local::now(),
            start: Duration::ZERO,
            end: Duration::ZERO,
            language: None,
            text: text.into(),
            will_translate,
            stt_time: Duration::ZERO,
        })
    }

    fn translation(id: u64, text: &str) -> Event {
        Event::Translation(Translation {
            id,
            text: text.into(),
            translate_time: Duration::ZERO,
        })
    }

    fn body(log: TxtLog) -> Vec<String> {
        let path = log.path().to_path_buf();
        drop(log);
        let text = std::fs::read_to_string(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        // Drop the "[HH:MM:SS]" / indent column.
        text.lines().map(|l| l[11..].to_string()).collect()
    }

    fn temp_log(name: &str, include_source: bool) -> TxtLog {
        let dir = std::env::temp_dir().join(format!("kikoeru-test-{}-{name}", std::process::id()));
        TxtLog::create(&dir, Local::now(), include_source).unwrap()
    }

    #[test]
    fn pairs_translations_with_their_source_even_out_of_order() {
        let mut log = temp_log("pairs", true);
        log.handle(&transcript(1, "one", true)).unwrap();
        log.handle(&transcript(2, "two", true)).unwrap();
        log.handle(&translation(2, "둘")).unwrap();
        log.handle(&translation(1, "하나")).unwrap();
        assert_eq!(body(log), ["two", "둘", "one", "하나"]);
    }

    #[test]
    fn untranslated_lines_are_kept() {
        let mut log = temp_log("untranslated", true);
        log.handle(&transcript(1, "same language", false)).unwrap();
        log.handle(&transcript(2, "translator failed", true))
            .unwrap();
        log.handle(&Event::Finished).unwrap();
        assert_eq!(body(log), ["same language", "translator failed"]);
    }

    #[test]
    fn source_can_be_left_out() {
        let mut log = temp_log("target-only", false);
        log.handle(&transcript(1, "one", true)).unwrap();
        log.handle(&translation(1, "하나")).unwrap();
        assert_eq!(body(log), ["하나"]);
    }
}
