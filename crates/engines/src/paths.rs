//! Where Kikoeru keeps its files: the XDG directories on Linux, the user's
//! `AppData` folders on Windows.

use std::path::PathBuf;

const APP: &str = "kikoeru";

/// `~/.config/kikoeru/config.toml`; on Windows
/// `%APPDATA%\kikoeru\config.toml`.
pub fn config_file() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(APP)
        .join("config.toml")
}

/// `~/.local/share/kikoeru`; on Windows `%LOCALAPPDATA%\kikoeru`, the folder
/// for what belongs to this machine: models are large, and are not to follow
/// a roaming profile around.
pub fn data_dir() -> PathBuf {
    dirs::data_local_dir()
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

/// Where the running graphical program listens for `kikoeru remote`: a socket
/// in the session's runtime directory. `None` if the session has none.
#[cfg(not(windows))]
pub fn control_socket() -> Option<PathBuf> {
    dirs::runtime_dir().map(|dir| dir.join("kikoeru.sock"))
}

/// Where the running graphical program listens for `kikoeru remote`: a named
/// pipe. Pipe names are shared by everyone logged in to the machine, so the
/// user's name is part of it.
#[cfg(windows)]
pub fn control_socket() -> Option<PathBuf> {
    let user = std::env::var("USERNAME").unwrap_or_default();
    Some(PathBuf::from(pipe_name(&user)))
}

#[cfg(any(windows, test))]
fn pipe_name(user: &str) -> String {
    // A backslash would end the name; the rest is kept plain for good measure.
    let user: String = user
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { '_' })
        .collect();
    format!(r"\\.\pipe\kikoeru-{user}")
}

/// Expands a leading `~/` (on Windows also `~\`).
pub fn expand_home(path: &str) -> PathBuf {
    let rest = path
        .strip_prefix("~/")
        .or_else(|| path.strip_prefix("~\\").filter(|_| cfg!(windows)));
    match (rest, dirs::home_dir()) {
        (Some(rest), Some(home)) => home.join(rest),
        _ => PathBuf::from(path),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_user_has_a_pipe_of_their_own() {
        assert_eq!(pipe_name("oscar"), r"\\.\pipe\kikoeru-oscar");
        assert_eq!(pipe_name("홍길동"), r"\\.\pipe\kikoeru-홍길동");
        assert_eq!(pipe_name(r"a\b c"), r"\\.\pipe\kikoeru-a_b_c");
    }

    #[test]
    fn only_a_leading_tilde_is_the_home_directory() {
        let home = dirs::home_dir().expect("the tests run with a home directory");
        assert_eq!(expand_home("~/models/x.gguf"), home.join("models/x.gguf"));
        assert_eq!(expand_home("/models/~/x"), PathBuf::from("/models/~/x"));
        assert_eq!(expand_home("~user/x"), PathBuf::from("~user/x"));
    }
}
