//! Local store for model files, filled on demand.

use std::fs::File;
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use kikoeru_core::registry::ModelResolver;

use crate::paths::expand_home;

/// Resolves the model references used in configuration:
///
/// - `hf:<owner>/<repo>/<file>`: a file from a Hugging Face repository
/// - `https://...`: any direct download
/// - anything else: a local path
///
/// Downloads are kept under `root` and reused.
pub struct ModelStore {
    root: PathBuf,
}

impl ModelStore {
    pub fn new(root: PathBuf) -> Self {
        Self { root }
    }

    /// Where a reference is (or will be) stored, and the URL to fetch it from.
    /// Local paths have no URL.
    fn locate(&self, reference: &str) -> Result<(PathBuf, Option<String>)> {
        if let Some(spec) = reference.strip_prefix("hf:") {
            let mut parts = spec.splitn(3, '/');
            let (Some(owner), Some(repo), Some(file)) = (parts.next(), parts.next(), parts.next())
            else {
                bail!("\"{reference}\" should look like hf:<owner>/<repo>/<file>");
            };
            let relative = Path::new("hf").join(owner).join(repo).join(file);
            let url = format!("https://huggingface.co/{owner}/{repo}/resolve/main/{file}");
            Ok((self.root.join(safe_relative(&relative)?), Some(url)))
        } else if let Some(rest) = reference
            .strip_prefix("https://")
            .or_else(|| reference.strip_prefix("http://"))
        {
            let rest = rest.split(['?', '#']).next().unwrap_or(rest);
            let relative = Path::new("url").join(as_file_names(rest));
            Ok((
                self.root.join(safe_relative(&relative)?),
                Some(reference.to_string()),
            ))
        } else {
            Ok((expand_home(reference), None))
        }
    }
}

impl ModelResolver for ModelStore {
    fn resolve(&self, reference: &str, status: &dyn Fn(String)) -> Result<PathBuf> {
        let (path, url) = self.locate(reference)?;
        if path.is_file() {
            return Ok(path);
        }
        let Some(url) = url else {
            bail!("model file {} does not exist", path.display());
        };
        download(&url, &path, status).with_context(|| format!("cannot download {url}"))?;
        Ok(path)
    }
}

/// The host and path of a URL as folder and file names. Windows forbids some
/// characters a URL may have: the `:` before a port, for one.
fn as_file_names(url_path: &str) -> String {
    match cfg!(windows) {
        true => url_path.replace([':', '*', '"', '<', '>', '|'], "_"),
        false => url_path.to_string(),
    }
}

/// Rejects references that would escape the store (`..`, absolute parts).
fn safe_relative(path: &Path) -> Result<&Path> {
    if path.components().all(|c| matches!(c, Component::Normal(_))) {
        Ok(path)
    } else {
        bail!("\"{}\" is not a valid model location", path.display())
    }
}

/// Downloads `url` to `dest`, reporting progress. The file appears at `dest`
/// only once complete.
pub fn download(url: &str, dest: &Path, status: &dyn Fn(String)) -> Result<()> {
    let name = dest
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("cannot create {}", parent.display()))?;
    }
    let partial = dest.with_file_name(format!("{name}.part"));

    let response = ureq::get(url).call()?;
    let total = response.body().content_length();
    let mut reader = response.into_body().into_reader();
    let mut file =
        File::create(&partial).with_context(|| format!("cannot create {}", partial.display()))?;

    let mut buf = vec![0u8; 1 << 20];
    let mut done: u64 = 0;
    let mut last_report = Instant::now();
    status(match total {
        Some(total) => format!("Downloading {name} ({})", megabytes(total)),
        None => format!("Downloading {name}"),
    });
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        file.write_all(&buf[..n])?;
        done += n as u64;
        if last_report.elapsed() >= Duration::from_secs(2) {
            last_report = Instant::now();
            status(match total {
                Some(total) => format!(
                    "Downloading {name}: {}% of {}",
                    done * 100 / total.max(1),
                    megabytes(total)
                ),
                None => format!("Downloading {name}: {}", megabytes(done)),
            });
        }
    }
    if let Some(total) = total
        && done != total
    {
        bail!("connection closed after {done} of {total} bytes");
    }
    file.sync_all()?;
    drop(file);
    std::fs::rename(&partial, dest)
        .with_context(|| format!("cannot move download to {}", dest.display()))?;
    status(format!("Downloaded {name}"));
    Ok(())
}

fn megabytes(bytes: u64) -> String {
    format!("{} MB", bytes.div_ceil(1_000_000))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> ModelStore {
        ModelStore::new(PathBuf::from("/store"))
    }

    #[test]
    fn hugging_face_references_map_to_a_url_and_a_stable_path() {
        let (path, url) = store()
            .locate("hf:ggerganov/whisper.cpp/ggml-base.bin")
            .unwrap();
        assert_eq!(
            path,
            Path::new("/store/hf/ggerganov/whisper.cpp/ggml-base.bin")
        );
        assert_eq!(
            url.as_deref(),
            Some("https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-base.bin")
        );
    }

    #[test]
    fn files_in_repository_subfolders_keep_their_folder() {
        let (path, url) = store().locate("hf:o/r/sub/dir/model.gguf").unwrap();
        assert_eq!(path, Path::new("/store/hf/o/r/sub/dir/model.gguf"));
        assert!(
            url.unwrap()
                .ends_with("/o/r/resolve/main/sub/dir/model.gguf")
        );
    }

    #[test]
    fn urls_are_stored_by_host_and_path() {
        let (path, url) = store()
            .locate("https://example.com/a/b/vad.onnx?download=1")
            .unwrap();
        assert_eq!(path, Path::new("/store/url/example.com/a/b/vad.onnx"));
        assert_eq!(
            url.as_deref(),
            Some("https://example.com/a/b/vad.onnx?download=1")
        );
    }

    #[test]
    fn local_paths_are_used_as_given() {
        let (path, url) = store().locate("/models/x.bin").unwrap();
        assert_eq!((path.as_path(), url), (Path::new("/models/x.bin"), None));
    }

    #[test]
    fn references_cannot_escape_the_store() {
        assert!(store().locate("hf:owner/repo/../../../etc/passwd").is_err());
        assert!(store().locate("hf:owner/..//x").is_err());
        assert!(store().locate("https://example.com/../../x").is_err());
        assert!(store().locate("hf:only/two").is_err());
    }
}
