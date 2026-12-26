//! Control of the running graphical program from the command line.
//!
//! `kikoeru remote ...` talks to the window over a Unix socket in the user's
//! runtime directory. It lets a script, or whoever is debugging, start and
//! stop listening, ask what the program is doing, and get pictures of its
//! windows, all without touching the mouse.
//!
//! A request is one line; the answer is `ok` or `error` on a line of its own
//! followed by text, and the end of the connection.

use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use kikoeru_engines::paths;

/// How long a request waits for the program to act on it.
const REPLY_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, PartialEq)]
pub enum Command {
    /// Report what the program is doing and its most recent problem.
    Status,
    Start,
    Stop,
    /// Save a picture of each window, into this directory if one is given.
    Screenshot(Option<PathBuf>),
    Quit,
}

impl Command {
    fn encode(&self) -> String {
        match self {
            Self::Status => "status".into(),
            Self::Start => "start".into(),
            Self::Stop => "stop".into(),
            Self::Screenshot(None) => "screenshot".into(),
            Self::Screenshot(Some(dir)) => format!("screenshot {}", dir.display()),
            Self::Quit => "quit".into(),
        }
    }

    fn decode(line: &str) -> Option<Self> {
        Some(match line.split_once(' ') {
            None => match line {
                "status" => Self::Status,
                "start" => Self::Start,
                "stop" => Self::Stop,
                "screenshot" => Self::Screenshot(None),
                "quit" => Self::Quit,
                _ => return None,
            },
            Some(("screenshot", dir)) if !dir.is_empty() => Self::Screenshot(Some(dir.into())),
            Some(_) => return None,
        })
    }
}

/// A command waiting to be carried out.
pub struct Request {
    pub command: Command,
    pub reply: Reply,
}

/// Where the outcome of a [`Request`] goes. Dropping it unanswered tells the
/// sender that nothing happened.
pub struct Reply(Sender<Result<String, String>>);

impl Reply {
    pub fn send(self, outcome: Result<String, String>) {
        let _ = self.0.send(outcome);
    }
}

/// The listening end, owned by the graphical program.
pub struct Server {
    path: PathBuf,
    requests: Receiver<Request>,
}

impl Server {
    /// Starts accepting commands. `wake` is called from another thread each
    /// time one is queued.
    pub fn start(wake: impl Fn() + Send + 'static) -> Result<Self> {
        let path = paths::control_socket().context("this session has no runtime directory")?;
        Self::start_at(path, wake)
    }

    fn start_at(path: PathBuf, wake: impl Fn() + Send + 'static) -> Result<Self> {
        if UnixStream::connect(&path).is_ok() {
            bail!("another Kikoeru window is already answering");
        }
        // Left behind by a run that did not exit cleanly.
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path)
            .with_context(|| format!("cannot listen at {}", path.display()))?;
        let (tx, requests) = mpsc::channel();
        std::thread::Builder::new()
            .name("kikoeru-remote".into())
            .spawn(move || {
                for stream in listener.incoming().flatten() {
                    let _ = serve(stream, &tx, &wake);
                }
            })?;
        Ok(Self { path, requests })
    }

    /// The commands received since the last call.
    pub fn requests(&self) -> impl Iterator<Item = Request> + '_ {
        self.requests.try_iter()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

fn serve(mut stream: UnixStream, requests: &Sender<Request>, wake: &dyn Fn()) -> Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(2)))?;
    let mut line = String::new();
    BufReader::new(&stream).read_line(&mut line)?;
    let outcome = match Command::decode(line.trim_end_matches('\n')) {
        None => Err("unknown command".to_string()),
        Some(command) => {
            let (reply, answer) = mpsc::channel();
            let request = Request {
                command,
                reply: Reply(reply),
            };
            if requests.send(request).is_err() {
                return Ok(());
            }
            wake();
            answer
                .recv_timeout(REPLY_TIMEOUT)
                .unwrap_or_else(|_| Err("the program did not answer".to_string()))
        }
    };
    match outcome {
        Ok(text) => write!(stream, "ok\n{text}")?,
        Err(reason) => write!(stream, "error\n{reason}")?,
    }
    Ok(())
}

/// Sends `command` to the running program and returns its answer.
pub fn send(command: &Command) -> Result<String> {
    let path = paths::control_socket().context("this session has no runtime directory")?;
    send_to(&path, command)
}

fn send_to(path: &Path, command: &Command) -> Result<String> {
    let mut stream = UnixStream::connect(path)
        .context("the Kikoeru window is not running (start it with `kikoeru`)")?;
    writeln!(stream, "{}", command.encode())?;
    let mut answer = String::new();
    stream.read_to_string(&mut answer)?;
    match answer.split_once('\n') {
        Some(("ok", text)) => Ok(text.to_string()),
        Some(("error", reason)) => bail!("{reason}"),
        _ => bail!("the program gave no answer"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_survive_the_wire() {
        for command in [
            Command::Status,
            Command::Start,
            Command::Stop,
            Command::Screenshot(None),
            Command::Screenshot(Some("/tmp/some dir/shots".into())),
            Command::Quit,
        ] {
            assert_eq!(Command::decode(&command.encode()), Some(command));
        }
        assert_eq!(Command::decode("dance"), None);
        assert_eq!(Command::decode("start now"), None);
    }

    /// A socket path of this test's own.
    fn socket(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("kikoeru-test-{}-{name}.sock", std::process::id()))
    }

    #[test]
    fn a_request_reaches_the_program_and_its_answer_comes_back() {
        let path = socket("answer");
        let (woken_tx, woken) = mpsc::channel();
        let server = Server::start_at(path.clone(), move || {
            let _ = woken_tx.send(());
        })
        .unwrap();

        let program = std::thread::spawn(move || {
            woken.recv().unwrap();
            let request = server.requests().next().unwrap();
            assert_eq!(request.command, Command::Start);
            request.reply.send(Ok("state: loading".into()));
            // A second request, refused.
            woken.recv().unwrap();
            let request = server.requests().next().unwrap();
            request.reply.send(Err("nothing to stop".into()));
            // A third, dropped without an answer.
            woken.recv().unwrap();
            drop(server.requests().next().unwrap());
            server
        });

        assert_eq!(send_to(&path, &Command::Start).unwrap(), "state: loading");
        let refused = send_to(&path, &Command::Stop).unwrap_err();
        assert_eq!(refused.to_string(), "nothing to stop");
        let ignored = send_to(&path, &Command::Status).unwrap_err();
        assert_eq!(ignored.to_string(), "the program did not answer");

        drop(program.join().unwrap());
        assert!(!path.exists(), "the socket is removed with the server");
    }

    #[test]
    fn a_second_program_does_not_take_over_the_socket() {
        let path = socket("second");
        let _first = Server::start_at(path.clone(), || {}).unwrap();
        assert!(Server::start_at(path, || {}).is_err());
    }

    #[test]
    fn nobody_listening_is_an_error() {
        assert!(send_to(&socket("nobody"), &Command::Status).is_err());
    }
}
