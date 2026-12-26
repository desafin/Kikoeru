//! One run of the pipeline, from loading models to shutdown, on a background
//! thread. Front ends start a session, read its [`Update`]s and stop it; they
//! never block on model loading.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result};
use crossbeam_channel::{Receiver, Sender, unbounded};
use kikoeru_core::audio::Stopper;
use kikoeru_core::config::Config;
use kikoeru_core::event::Event;
use kikoeru_core::pipeline::{Parts, Pipeline};
use kikoeru_core::registry::BuildContext;
use kikoeru_core::sink::TxtLog;
use kikoeru_engines::models::ModelStore;
use kikoeru_engines::paths;

#[derive(Debug, Clone)]
pub enum Update {
    /// Progress while models are fetched and loaded.
    Loading(String),
    /// Capture has begun.
    Listening {
        source: String,
        /// The session log, if one is being written.
        log: Option<PathBuf>,
    },
    Pipeline(Event),
    /// The session is over. Carries the reason if it could not start. Always
    /// the last update.
    Ended(Option<String>),
}

pub struct Session {
    updates: Receiver<Update>,
    control: Arc<Control>,
}

#[derive(Default)]
struct Control {
    stop_requested: AtomicBool,
    /// Present once the pipeline is running.
    pipeline: Mutex<Option<Stopper>>,
}

impl Control {
    fn stop(&self) {
        self.stop_requested.store(true, Ordering::Relaxed);
        if let Some(pipeline) = &*self.pipeline.lock().unwrap() {
            pipeline.stop();
        }
    }
}

impl Session {
    /// Starts `profile` of `config`. `wake` is called after every update is
    /// queued, from the session's thread: use it to wake an event loop.
    pub fn start(config: Config, profile: String, wake: impl Fn() + Send + 'static) -> Self {
        let (tx, updates) = unbounded();
        let control = Arc::new(Control::default());
        let worker_control = control.clone();
        // The session is detached, not joined: loading a model cannot be
        // interrupted, and nobody should have to wait for it to finish.
        std::thread::Builder::new()
            .name("kikoeru-session".into())
            .spawn(move || {
                let out = Output {
                    tx,
                    wake: Box::new(wake),
                };
                let failure = run(&config, &profile, &worker_control, &out)
                    .err()
                    .map(|e| format!("{e:#}"));
                out.send(Update::Ended(failure));
            })
            .expect("cannot spawn session thread");
        Self { updates, control }
    }

    pub fn updates(&self) -> &Receiver<Update> {
        &self.updates
    }

    /// Asks the session to end. It does so once in-flight work is abandoned,
    /// or, if models are still loading, as soon as loading finishes.
    /// [`Update::Ended`] follows.
    pub fn stop(&self) {
        self.control.stop();
    }

    /// What [`Session::stop`] does, for signal handlers.
    pub fn stopper(&self) -> impl Fn() + Send + Sync + 'static {
        let control = self.control.clone();
        move || control.stop()
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.control.stop();
    }
}

struct Output {
    tx: Sender<Update>,
    wake: Box<dyn Fn() + Send>,
}

impl Output {
    fn send(&self, update: Update) {
        let _ = self.tx.send(update);
        (self.wake)();
    }
}

fn run(config: &Config, profile: &str, control: &Control, out: &Output) -> Result<()> {
    let registry = kikoeru_engines::registry();
    let store = ModelStore::new(paths::models_dir());
    let status = |message: String| out.send(Update::Loading(message));
    let ctx = BuildContext {
        models: &store,
        status: &status,
    };

    let started = chrono::Local::now();
    let parts = Parts::build(config, profile, &registry, &ctx)
        .with_context(|| format!("cannot start profile \"{profile}\""))?;
    if control.stop_requested.load(Ordering::Relaxed) {
        return Ok(());
    }

    let mut log = match config.log.enabled {
        true => {
            let dir = config
                .log
                .dir
                .clone()
                .unwrap_or_else(paths::default_log_dir);
            Some(TxtLog::create(&dir, started, config.log.include_source)?)
        }
        false => None,
    };
    out.send(Update::Listening {
        source: parts.source.describe(),
        log: log.as_ref().map(|log| log.path().to_path_buf()),
    });

    let pipeline = Pipeline::start(parts);
    *control.pipeline.lock().unwrap() = Some(pipeline.stopper());
    if control.stop_requested.load(Ordering::Relaxed) {
        // Stop was requested between the check above and the pipeline existing.
        pipeline.stop();
    }

    let mut log_failed = false;
    for event in pipeline.events() {
        if let Some(log) = &mut log
            && let Err(e) = log.handle(&event)
            && !log_failed
        {
            log_failed = true;
            out.send(Update::Pipeline(Event::Error(format!(
                "session log: {e:#}"
            ))));
        }
        out.send(Update::Pipeline(event));
    }
    pipeline.join();
    Ok(())
}
