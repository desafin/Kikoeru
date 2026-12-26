//! Where Kikoeru keeps its files, following the XDG conventions.

use std::path::PathBuf;

const APP: &str = "kikoeru";

/// `~/.config/kikoeru/config.toml`
pub fn config_file() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(APP)
        .join("config.toml")
}

/// `~/.local/share/kikoeru`
pub fn data_dir() -> PathBuf {
    dirs::data_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(APP)
}

/// Downloaded models.
pub fn models_dir() -> PathBuf {
    data_dir().join("models")
}

/// Session logs: a `Kikoeru` folder in the user's documents, where they are
/// easy to find.
pub fn default_log_dir() -> PathBuf {
    match dirs::document_dir() {
        Some(documents) => documents.join("Kikoeru"),
        None => data_dir().join("logs"),
    }
}

/// Where the running graphical program listens for `kikoeru remote`. `None`
/// if the session has no runtime directory to keep it in.
pub fn control_socket() -> Option<PathBuf> {
    dirs::runtime_dir().map(|dir| dir.join("kikoeru.sock"))
}

/// Expands a leading `~/`.
pub fn expand_home(path: &str) -> PathBuf {
    match (path.strip_prefix("~/"), dirs::home_dir()) {
        (Some(rest), Some(home)) => home.join(rest),
        _ => PathBuf::from(path),
    }
}
