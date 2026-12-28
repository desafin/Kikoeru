//! Control of the running graphical program from the command line.
//!
//! `kikoeru remote ...` talks to the window over a Unix socket in the user's
//! runtime directory, or on Windows over a named pipe. It lets a script, or
//! whoever is debugging, start and stop listening, ask what the program is
//! doing, and get pictures of its windows, all without touching the mouse.
//!
//! A request is one line; the answer is `ok` or `error` on a line of its own
//! followed by text, and the end of the connection.

use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use kikoeru_engines::paths;

use self::transport::{Listener, Stream};

/// How long a request waits for the program to act on it.
const REPLY_TIMEOUT: Duration = Duration::from_secs(10);

/// How long the program waits for a client to send its request or to take the
/// answer, before it turns to the next one.
const CLIENT_TIMEOUT: Duration = Duration::from_millis(if cfg!(test) { 300 } else { 2000 });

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
        let mut listener = Listener::bind(&path)?;
        let (tx, requests) = mpsc::channel();
        std::thread::Builder::new()
            .name("kikoeru-remote".into())
            .spawn(move || {
                loop {
                    match listener.accept() {
                        Ok(stream) => drop(serve(stream, &tx, &wake)),
                        // Whatever is wrong, do not ask again at full speed.
                        Err(_) => std::thread::sleep(Duration::from_millis(100)),
                    }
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
        transport::remove(&self.path);
    }
}

fn serve(stream: Stream, requests: &Sender<Request>, wake: &dyn Fn()) -> Result<()> {
    let mut line = String::new();
    transport::unhurried(&stream, || BufReader::new(&stream).read_line(&mut line))?;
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
    let answer = match outcome {
        Ok(text) => format!("ok\n{text}"),
        Err(reason) => format!("error\n{reason}"),
    };
    // Closing the connection afterwards leaves the answer there to be read.
    transport::unhurried(&stream, || (&stream).write_all(answer.as_bytes()))?;
    Ok(())
}

/// Sends `command` to the running program and returns its answer.
pub fn send(command: &Command) -> Result<String> {
    let path = paths::control_socket().context("this session has no runtime directory")?;
    send_to(&path, command)
}

fn send_to(path: &Path, command: &Command) -> Result<String> {
    let mut stream = transport::connect(path)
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

/// The connection between `kikoeru remote` and the window: a Unix socket.
#[cfg(unix)]
mod transport {
    use std::io;
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::Path;

    use anyhow::{Context, Result, bail};

    use super::CLIENT_TIMEOUT;

    pub type Stream = UnixStream;

    pub struct Listener(UnixListener);

    impl Listener {
        /// Starts listening at `path`, unless a program already does.
        pub fn bind(path: &Path) -> Result<Self> {
            if UnixStream::connect(path).is_ok() {
                bail!("another Kikoeru window is already answering");
            }
            // Left behind by a run that did not exit cleanly.
            let _ = std::fs::remove_file(path);
            let listener = UnixListener::bind(path)
                .with_context(|| format!("cannot listen at {}", path.display()))?;
            Ok(Self(listener))
        }

        /// Waits for the next client.
        pub fn accept(&mut self) -> io::Result<Stream> {
            let (stream, _) = self.0.accept()?;
            stream.set_read_timeout(Some(CLIENT_TIMEOUT))?;
            stream.set_write_timeout(Some(CLIENT_TIMEOUT))?;
            Ok(stream)
        }
    }

    pub fn connect(path: &Path) -> io::Result<Stream> {
        UnixStream::connect(path)
    }

    /// Runs `io` on `stream` without waiting forever for the client: the
    /// socket has its timeouts.
    pub fn unhurried<T>(_stream: &Stream, io: impl FnOnce() -> io::Result<T>) -> io::Result<T> {
        io()
    }

    /// Called when the listening program ends.
    pub fn remove(path: &Path) {
        let _ = std::fs::remove_file(path);
    }
}

/// The connection between `kikoeru remote` and the window: a named pipe.
///
/// A pipe has instances, each of which serves one client and is then closed;
/// the name lasts as long as one of them is open.
#[cfg(windows)]
mod transport {
    use std::fs::{File, OpenOptions};
    use std::io;
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::{AsRawHandle, FromRawHandle};
    use std::path::Path;
    use std::ptr::{null, null_mut};
    use std::sync::mpsc::{self, RecvTimeoutError};
    use std::time::{Duration, Instant};

    use anyhow::{Context, Result, bail};
    use windows_sys::Win32::Foundation::{
        ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS, ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED, HANDLE,
        INVALID_HANDLE_VALUE,
    };
    use windows_sys::Win32::System::IO::CancelIoEx;

    use super::CLIENT_TIMEOUT;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX, SECURITY_IDENTIFICATION,
    };
    use windows_sys::Win32::System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS,
        PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
    };

    /// How long a client waits for an instance that is free.
    const BUSY_TIMEOUT: Duration = Duration::from_secs(2);

    pub type Stream = File;

    pub struct Listener {
        /// The pipe's name as Windows takes it.
        name: Vec<u16>,
        /// The instance the next client will reach.
        waiting: File,
    }

    impl Listener {
        /// Starts listening at `path`, unless a program already does.
        pub fn bind(path: &Path) -> Result<Self> {
            let name: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
            let waiting = match instance(&name, true) {
                Ok(pipe) => pipe,
                // A name that is being served cannot be claimed as its first
                // instance.
                Err(e)
                    if [ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS]
                        .map(|code| Some(code as i32))
                        .contains(&e.raw_os_error()) =>
                {
                    bail!("another Kikoeru window is already answering")
                }
                Err(e) => {
                    return Err(e).with_context(|| format!("cannot listen at {}", path.display()));
                }
            };
            Ok(Self { name, waiting })
        }

        /// Waits for the next client.
        pub fn accept(&mut self) -> io::Result<Stream> {
            // SAFETY: the handle is a pipe of ours that stays open for the
            // call; without an OVERLAPPED the call returns when a client is
            // there.
            let connected =
                match unsafe { ConnectNamedPipe(self.waiting.as_raw_handle(), null_mut()) } {
                    0 => match io::Error::last_os_error() {
                        // A client that arrived before we began to wait.
                        e if e.raw_os_error() == Some(ERROR_PIPE_CONNECTED as i32) => Ok(()),
                        // A client that had already left again, most likely.
                        e => Err(e),
                    },
                    _ => Ok(()),
                };
            // The next client gets an instance of its own, made before this
            // one is answered so that the name is never left unserved.
            let next = instance(&self.name, false)?;
            let stream = std::mem::replace(&mut self.waiting, next);
            connected.map(|()| stream)
        }
    }

    fn instance(name: &[u16], first: bool) -> io::Result<File> {
        let first = if first {
            FILE_FLAG_FIRST_PIPE_INSTANCE
        } else {
            0
        };
        // SAFETY: `name` ends in a NUL and outlives the call. No security
        // attributes: the default lets only this user (and administrators)
        // write to the pipe, which a request needs.
        let handle = unsafe {
            CreateNamedPipeW(
                name.as_ptr(),
                PIPE_ACCESS_DUPLEX | first,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                PIPE_UNLIMITED_INSTANCES,
                4096,
                4096,
                0,
                null(),
            )
        };
        if handle == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: the handle is valid and nothing else owns it.
        Ok(unsafe { File::from_raw_handle(handle) })
    }

    pub fn connect(path: &Path) -> io::Result<Stream> {
        let deadline = Instant::now() + BUSY_TIMEOUT;
        loop {
            let opened = OpenOptions::new()
                .read(true)
                .write(true)
                // Whoever serves the pipe learns who we are, and no more.
                .security_qos_flags(SECURITY_IDENTIFICATION)
                .open(path);
            match opened {
                // The window is busy with another client for a moment.
                Err(e)
                    if e.raw_os_error() == Some(ERROR_PIPE_BUSY as i32)
                        && Instant::now() < deadline =>
                {
                    std::thread::sleep(Duration::from_millis(20));
                }
                opened => return opened,
            }
        }
    }

    /// Runs `io` on `stream` without waiting forever for the client. A pipe
    /// has no timeouts, so another thread calls off what takes too long.
    pub fn unhurried<T>(stream: &Stream, io: impl FnOnce() -> io::Result<T>) -> io::Result<T> {
        let pipe = stream.as_raw_handle() as usize;
        let (done, waiting) = mpsc::channel::<()>();
        std::thread::scope(|scope| {
            scope.spawn(move || {
                if waiting.recv_timeout(CLIENT_TIMEOUT) == Err(RecvTimeoutError::Timeout) {
                    // SAFETY: the stream is borrowed for the whole scope, so
                    // its handle is open.
                    unsafe { CancelIoEx(pipe as HANDLE, null()) };
                }
            });
            let outcome = io();
            drop(done);
            outcome
        })
    }

    /// Called when the listening program ends. The pipe goes with its last
    /// instance.
    pub fn remove(_path: &Path) {}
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

    /// A socket path (on Windows, a pipe name) of this test's own.
    fn socket(name: &str) -> PathBuf {
        let name = format!("kikoeru-test-{}-{name}", std::process::id());
        match cfg!(windows) {
            true => PathBuf::from(format!(r"\\.\pipe\{name}")),
            false => std::env::temp_dir().join(format!("{name}.sock")),
        }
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
        #[cfg(unix)]
        assert!(!path.exists(), "the socket is removed with the server");
    }

    #[test]
    fn a_second_program_does_not_take_over_the_socket() {
        let path = socket("second");
        let _first = Server::start_at(path.clone(), || {}).unwrap();
        assert!(Server::start_at(path, || {}).is_err());
    }

    #[test]
    fn a_client_that_says_nothing_does_not_hold_up_the_next() {
        let path = socket("silent");
        let (woken_tx, woken) = mpsc::channel();
        let server = Server::start_at(path.clone(), move || {
            let _ = woken_tx.send(());
        })
        .unwrap();
        let _silent = transport::connect(&path).unwrap();

        let program = std::thread::spawn(move || {
            woken.recv().unwrap();
            let request = server.requests().next().unwrap();
            request.reply.send(Ok("still here".into()));
            server
        });
        assert_eq!(send_to(&path, &Command::Status).unwrap(), "still here");
        drop(program.join().unwrap());
    }

    #[test]
    fn nobody_listening_is_an_error() {
        assert!(send_to(&socket("nobody"), &Command::Status).is_err());
    }
}
