//! Translation with a GGUF model served by llama.cpp's `llama-server`, which
//! this engine starts and stops itself.
//!
//! The model runs in its own process: its memory is released the moment the
//! pipeline is dropped (switching profiles is a restart), and a crash or
//! out-of-memory there cannot take the application down.

use std::fs::File;
use std::net::TcpListener;
#[cfg(target_os = "linux")]
use std::os::unix::process::CommandExt;
#[cfg(windows)]
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use kikoeru_core::config::EngineSpec;
use kikoeru_core::registry::BuildContext;
use kikoeru_core::translate::{ChatMessage, Role, TranslateRequest, Translator, chat_prompt};
use serde::Deserialize;

use crate::chat::{ChatClient, Sampling};
use crate::paths;

#[cfg(not(windows))]
const INSTALL_HINT: &str = "llama-server was not found. Install llama.cpp \
    (Ubuntu: sudo apt install llama.cpp-tools libggml0-backend-vulkan) or set \
    `binary = \"/path/to/llama-server\"` for this translator.";
#[cfg(windows)]
const INSTALL_HINT: &str = "llama-server.exe was not found. Install llama.cpp \
    (winget install llama.cpp, then start Kikoeru again), unpack a llama.cpp release into \
    Kikoeru's folder, or set `binary = 'C:\\path\\to\\llama-server.exe'` for this translator.";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Params {
    /// GGUF model reference.
    model: String,
    /// Path to `llama-server`. Default: the one beside Kikoeru's own
    /// executable, or else on `PATH`.
    binary: Option<PathBuf>,
    /// Layers to run on the GPU. Default: as many as fit in free GPU memory,
    /// which llama-server works out itself; the rest run on the CPU.
    gpu_layers: Option<u32>,
    /// Prompt window in tokens. Subtitle lines are short, so this stays small.
    #[serde(default = "default_context_size")]
    context_size: u32,
    /// Further `llama-server` arguments, e.g. `["--reasoning-budget", "0"]`.
    #[serde(default)]
    extra_args: Vec<String>,
    /// How long the model may take to load.
    #[serde(default = "default_startup_secs")]
    startup_timeout_secs: u64,
    #[serde(flatten)]
    sampling: Sampling,
}

fn default_context_size() -> u32 {
    4096
}
fn default_startup_secs() -> u64 {
    180
}

pub fn build(spec: &EngineSpec, ctx: &BuildContext<'_>) -> Result<Box<dyn Translator>> {
    let params: Params = spec.params()?;
    let binary = match &params.binary {
        Some(path) => path.clone(),
        None => find_program("llama-server").context(INSTALL_HINT)?,
    };
    let model = ctx.model(&params.model)?;
    ctx.status(format!(
        "Loading translator {}",
        model.file_name().unwrap_or_default().to_string_lossy()
    ));
    Ok(Box::new(LlamaServer::start(&binary, &model, &params)?))
}

pub struct LlamaServer {
    child: Child,
    client: ChatClient,
    /// Ends the server if we die without doing so ourselves.
    #[cfg(windows)]
    _job: Option<job::KillOnClose>,
}

impl LlamaServer {
    fn start(binary: &Path, model: &Path, params: &Params) -> Result<Self> {
        let port = free_port()?;
        let log_path = paths::data_dir().join("llama-server.log");
        std::fs::create_dir_all(paths::data_dir())?;
        let log = File::create(&log_path)
            .with_context(|| format!("cannot create {}", log_path.display()))?;

        let mut command = Command::new(binary);
        command
            .arg("--model")
            .arg(model)
            .args(["--host", "127.0.0.1", "--port", &port.to_string()])
            .args(["--ctx-size", &params.context_size.to_string()])
            // One request at a time; more slots would split the context window.
            .args(["--parallel", "1"])
            .arg("--no-webui")
            .args(&params.extra_args)
            .stdin(Stdio::null())
            .stdout(log.try_clone()?)
            .stderr(log);
        if let Some(layers) = params.gpu_layers {
            command.args(["--n-gpu-layers", &layers.to_string()]);
        }
        // The server must not outlive us: a crash here would otherwise leave
        // a model holding GPU memory. On Linux the kernel is told to stop it
        // when we die; on Windows a job object does the same (below).
        //
        // SAFETY: prctl is async-signal-safe and touches no shared state.
        #[cfg(target_os = "linux")]
        unsafe {
            command.pre_exec(|| {
                libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
                Ok(())
            });
        }
        // A console program gets a console window of its own when a program
        // without one starts it. Its output goes to the log, so it needs none.
        #[cfg(windows)]
        command.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
        let child = command
            .spawn()
            .with_context(|| format!("cannot run {}", binary.display()))?;

        let mut server = Self {
            // Best effort: without the job the server still works, and is
            // still stopped whenever we exit in an orderly way.
            #[cfg(windows)]
            _job: job::KillOnClose::adopt(&child).ok(),
            child,
            client: ChatClient::new(
                &format!("http://127.0.0.1:{port}/v1"),
                "default",
                None,
                params.sampling.clone(),
            ),
        };
        server
            .wait_until_ready(port, Duration::from_secs(params.startup_timeout_secs))
            .with_context(|| format!("llama-server did not start (log: {})", log_path.display()))
            .map_err(|e| match tail(&log_path, 8) {
                Some(lines) => e.context(format!("last output:\n{lines}")),
                None => e,
            })?;
        // The first request pays for one-time GPU setup (several seconds with
        // Vulkan). Spend that now rather than on the first subtitle.
        let warm_up = [ChatMessage {
            role: Role::User,
            content: "Hello".into(),
        }];
        server
            .client
            .complete(&warm_up, &mut |_| {})
            .context("llama-server started but cannot generate")?;
        Ok(server)
    }

    fn wait_until_ready(&mut self, port: u16, timeout: Duration) -> Result<()> {
        let agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(2)))
            .build()
            .new_agent();
        let url = format!("http://127.0.0.1:{port}/health");
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(status) = self.child.try_wait()? {
                bail!("it exited during startup ({status})");
            }
            // 503 while the model loads, 200 once it can answer.
            if agent
                .get(&url)
                .call()
                .is_ok_and(|r| r.status().is_success())
            {
                return Ok(());
            }
            if Instant::now() >= deadline {
                bail!("the model was not ready after {} s", timeout.as_secs());
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    }
}

impl Translator for LlamaServer {
    fn translate(
        &mut self,
        req: &TranslateRequest<'_>,
        on_delta: &mut dyn FnMut(&str),
    ) -> Result<String> {
        self.client.complete(&chat_prompt(req), on_delta)
    }
}

impl Drop for LlamaServer {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// `program` beside our own executable, where someone may have unpacked it,
/// or else on `PATH`.
fn find_program(program: &str) -> Option<PathBuf> {
    let file = format!("{program}{}", std::env::consts::EXE_SUFFIX);
    let beside = std::env::current_exe()
        .ok()
        .and_then(|exe| Some(exe.parent()?.to_path_buf()));
    let path = std::env::var_os("PATH").unwrap_or_default();
    beside
        .into_iter()
        .chain(std::env::split_paths(&path))
        .map(|dir| dir.join(&file))
        .find(|candidate| candidate.is_file())
}

fn free_port() -> Result<u16> {
    Ok(TcpListener::bind("127.0.0.1:0")?.local_addr()?.port())
}

fn tail(path: &Path, lines: usize) -> Option<String> {
    let text = std::fs::read_to_string(path).ok()?;
    let all: Vec<&str> = text.lines().collect();
    let last = &all[all.len().saturating_sub(lines)..];
    (!last.is_empty()).then(|| last.join("\n"))
}

#[cfg(windows)]
mod job {
    use std::io;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use std::process::Child;

    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
        SetInformationJobObject,
    };

    /// A job object whose processes Windows ends when the last handle to it
    /// closes. We hold the only one, so that happens when we exit, however
    /// we exit.
    pub struct KillOnClose(OwnedHandle);

    impl KillOnClose {
        /// Puts `child` into a job of its own.
        pub fn adopt(child: &Child) -> io::Result<Self> {
            // SAFETY: no attributes and no name are valid arguments; a handle
            // that is not null is a new job object of ours.
            let job = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
            if job.is_null() {
                return Err(io::Error::last_os_error());
            }
            // SAFETY: the handle is valid and nothing else owns it.
            let job = Self(unsafe { OwnedHandle::from_raw_handle(job) });

            let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            // SAFETY: `limits` is the structure this information class takes,
            // and the length given is its own.
            let set = unsafe {
                SetInformationJobObject(
                    job.0.as_raw_handle(),
                    JobObjectExtendedLimitInformation,
                    (&raw const limits).cast(),
                    size_of_val(&limits) as u32,
                )
            };
            if set == 0 {
                return Err(io::Error::last_os_error());
            }
            // SAFETY: both handles are valid for the duration of the call.
            if unsafe { AssignProcessToJobObject(job.0.as_raw_handle(), child.as_raw_handle()) }
                == 0
            {
                return Err(io::Error::last_os_error());
            }
            Ok(job)
        }
    }

    #[cfg(test)]
    mod tests {
        use std::process::{Command, Stdio};
        use std::time::{Duration, Instant};

        use super::KillOnClose;

        #[test]
        fn closing_the_job_ends_the_process_in_it() {
            // Waits for a key that is never pressed.
            let mut child = Command::new("cmd")
                .args(["/c", "pause"])
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .spawn()
                .unwrap();
            let job = KillOnClose::adopt(&child).unwrap();
            assert!(child.try_wait().unwrap().is_none(), "it is still waiting");
            drop(job);

            let deadline = Instant::now() + Duration::from_secs(10);
            while child.try_wait().unwrap().is_none() {
                if Instant::now() > deadline {
                    let _ = child.kill();
                    panic!("the process outlived its job");
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    }
}
