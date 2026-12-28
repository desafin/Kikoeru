//! Graphical front end: a subtitle overlay and a control window.
//!
//! The overlay is the application's root window and the controls are a child
//! of it. That order matters: a window that is minimized stops being drawn,
//! and the controls will be minimized while a video plays. The overlay never
//! is.
//!
//! Each window is drawn on its own, when it has something new to show, so
//! what they share ([`State`]) sits behind a lock.

mod fonts;
mod overlay;
mod screenshot;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow};
use eframe::egui::mutex::Mutex;
use eframe::egui::{
    self, Align, Button, CentralPanel, Color32, ComboBox, Context, Label, Layout, RichText,
    ScrollArea, Sense, Slider, Ui, ViewportBuilder, ViewportCommand, ViewportId, WindowLevel,
};
use kikoeru_core::audio::{AudioChoice, AudioKind};
use kikoeru_core::config::Config;
use kikoeru_core::event::Event;
use kikoeru_engines::paths;
use serde::{Deserialize, Serialize};
#[cfg(target_os = "linux")]
use winit::platform::x11::EventLoopBuilderExtX11;

use crate::remote::{self, Command};
use crate::session::{Session, Update};
use crate::subtitles::Subtitles;

/// Space left under the overlay when it is first placed.
const DEFAULT_BOTTOM_MARGIN: f32 = 110.0;

const LANGUAGES: &[(&str, &str)] = &[("auto", "자동 감지"), ("en", "영어"), ("ja", "일본어")];

/// The audio source entry that leaves the choice to the configuration file.
const CONFIGURED_SOURCE: &str = "설정 파일에 적힌 대로";

/// Below this peak the input counts as silent (about -50 dB).
const AUDIBLE: f32 = 0.003;
/// Silence this long while listening is worth pointing out.
const QUIET_HINT_AFTER: Duration = Duration::from_secs(5);

const GREEN: Color32 = Color32::from_rgb(120, 200, 140);
const AMBER: Color32 = Color32::from_rgb(240, 180, 90);

/// Opens the windows. With `start`, listening begins at once.
pub fn run(config_path: PathBuf, start: bool) -> Result<()> {
    let prefs_hint = Prefs::default();
    let options = eframe::NativeOptions {
        viewport: ViewportBuilder::default()
            .with_title("Kikoeru subtitles")
            .with_app_id("kikoeru")
            .with_inner_size(overlay::window_size(&prefs_hint))
            .with_decorations(false)
            .with_transparent(true)
            .with_always_on_top()
            .with_taskbar(false)
            .with_resizable(false)
            .with_active(false)
            .with_mouse_passthrough(true),
        // The overlay is placed from our own preferences.
        persist_window: false,
        #[cfg(target_os = "linux")]
        event_loop_builder: Some(Box::new(|builder| {
            // Wayland gives applications no way to stay above other windows or
            // to choose where they appear, and an overlay needs both. X11 (via
            // XWayland on a Wayland desktop) allows them.
            if std::env::var_os("DISPLAY").is_some() {
                builder.with_x11();
            }
        })),
        ..Default::default()
    };
    eframe::run_native(
        "kikoeru",
        options,
        Box::new(move |cc| Ok(Box::new(App::new(cc, config_path, start)))),
    )
    .map_err(|e| anyhow!("cannot start the graphical interface: {e}"))
}

/// What the user chose in the interface; restored on the next launch.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Prefs {
    /// Profile to run. Unset: the configuration's default.
    profile: Option<String>,
    /// Spoken language. Unset: the configuration's setting.
    language: Option<String>,
    show_overlay: bool,
    /// Show the original text above each translation, and live while spoken.
    show_source: bool,
    font_size: f32,
    overlay_width: f32,
    /// Opacity of the box behind the text; 0 draws none.
    background: f32,
    /// Translated lines on screen at once.
    max_lines: usize,
    /// Seconds a line stays up after it last changed.
    linger_secs: f32,
    /// Top-left corner of the overlay. Unset: bottom centre of the screen.
    overlay_pos: Option<[f32; 2]>,
    /// What to listen to. Unset: what the configuration says.
    audio: Option<AudioPick>,
}

/// An audio source chosen in the interface.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct AudioPick {
    /// The audio engine the choice belongs to; it means nothing to another.
    engine: String,
    /// What the choice was called when it was made.
    label: String,
    /// Laid over the engine's configured settings.
    settings: BTreeMap<String, String>,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            profile: None,
            language: None,
            show_overlay: true,
            show_source: false,
            font_size: 34.0,
            overlay_width: 1100.0,
            background: 0.0,
            max_lines: 2,
            linger_secs: 8.0,
            overlay_pos: None,
            audio: None,
        }
    }
}

enum Phase {
    Idle,
    Loading(String),
    Listening(String),
    Stopping,
}

/// The application as the window toolkit sees it.
struct App {
    state: Arc<Mutex<State>>,
    /// Commands from `kikoeru remote`, if the socket could be opened.
    remote: Option<remote::Server>,
}

/// Everything the two windows show and change.
struct State {
    config_path: PathBuf,
    /// The configuration as last loaded, or why it could not be.
    config: Result<Config, String>,
    prefs: Prefs,
    session: Option<Session>,
    phase: Phase,
    /// The most recent problem, shown until the next start.
    problem: Option<String>,
    log_path: Option<PathBuf>,
    subtitles: Subtitles,
    /// The overlay is unlocked so it can be dragged.
    adjusting: bool,
    /// Size and click-through state last sent to the overlay window.
    applied_size: Option<egui::Vec2>,
    applied_adjusting: Option<bool>,
    /// Frames of the overlay drawn so far.
    frames: u64,
    fonts_ok: bool,
    /// What the audio engine offers to listen to, or why it could not say.
    /// `None`: the engine has nothing to choose from.
    audio_choices: Option<Result<Vec<AudioChoice>, String>>,
    /// Loudest recent input sample, and when it arrived.
    level: f32,
    level_at: Instant,
    /// When audible input last arrived, or listening began.
    heard_at: Instant,
    /// Outcome of the last screenshot, written when its files are.
    shot_note: Arc<Mutex<Option<String>>>,
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>, config_path: PathBuf, start: bool) -> Self {
        let ctx = &cc.egui_ctx;
        let fonts_ok = fonts::install(ctx);
        let prefs: Prefs = cc
            .storage
            .and_then(|storage| eframe::get_value(storage, eframe::APP_KEY))
            .unwrap_or_default();
        let now = Instant::now();
        let mut state = State {
            config: load_config(&config_path),
            config_path,
            prefs,
            session: None,
            phase: Phase::Idle,
            problem: None,
            log_path: None,
            subtitles: Subtitles::default(),
            adjusting: false,
            applied_size: None,
            applied_adjusting: None,
            frames: 0,
            fonts_ok,
            audio_choices: None,
            level: 0.0,
            level_at: now,
            heard_at: now,
            shot_note: Arc::default(),
        };
        state.refresh_audio_choices();
        if start {
            state.start(ctx);
        }

        let remote = remote::Server::start({
            let ctx = ctx.clone();
            move || ctx.request_repaint_of(ViewportId::ROOT)
        });
        if let Err(e) = &remote {
            eprintln!("`kikoeru remote` will not reach this window: {e:#}");
        }
        Self {
            state: Arc::new(Mutex::new(state)),
            remote: remote.ok(),
        }
    }

    /// Carries out what `kikoeru remote` asked for since the last frame.
    fn serve_remote(&self, ctx: &Context) {
        let Some(remote) = &self.remote else { return };
        for request in remote.requests() {
            let mut state = self.state.lock();
            let reply = request.reply;
            match request.command {
                Command::Status => reply.send(Ok(state.status())),
                Command::Start => {
                    if state.session.is_none() {
                        state.start(ctx);
                    }
                    reply.send(Ok(state.status()));
                }
                Command::Stop => {
                    state.stop();
                    reply.send(Ok(state.status()));
                }
                Command::Screenshot(dir) => state.screenshots(ctx, dir, move |outcome| {
                    reply.send(outcome.map(|files| {
                        let files: Vec<_> = files.iter().map(|f| f.display().to_string()).collect();
                        files.join("\n")
                    }));
                }),
                Command::Quit => {
                    ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::Close);
                    reply.send(Ok(String::new()));
                }
            }
            ctx.request_repaint_of(controls_id());
        }
    }
}

impl State {
    /// Asks the audio engine again what there is to listen to.
    fn refresh_audio_choices(&mut self) {
        self.audio_choices = self.config.as_ref().ok().and_then(|config| {
            let choices = kikoeru_engines::registry().audio_choices(&config.audio.engine)?;
            Some(choices.map_err(|e| format!("{e:#}")))
        });
    }

    /// The saved audio source, if it is for the engine now configured.
    fn audio_pick(&self, config: &Config) -> Option<&AudioPick> {
        self.prefs
            .audio
            .as_ref()
            .filter(|pick| pick.engine == config.audio.engine)
    }

    /// Words for what will be, or is being, listened to.
    fn audio_label(&self, config: &Config) -> String {
        match &self.audio_choices {
            Some(Ok(choices)) => {
                let configured = config.audio.has_settings();
                current_audio(choices, self.audio_pick(config), configured).1
            }
            _ => format!("설정 파일에서 지정 ({})", config.audio.engine),
        }
    }

    /// The program's condition in plain lines, for `kikoeru remote status`.
    fn status(&self) -> String {
        let (state, detail) = match &self.phase {
            Phase::Idle => ("idle", ""),
            Phase::Loading(message) => ("loading", message.as_str()),
            Phase::Listening(source) => ("listening", source.as_str()),
            Phase::Stopping => ("stopping", ""),
        };
        let mut lines = vec![format!("state: {state}")];
        if !detail.is_empty() {
            lines.push(format!("detail: {detail}"));
        }
        if let Ok(config) = &self.config {
            lines.push(format!("profile: {}", self.profile(config)));
            lines.push(format!("audio: {}", self.audio_label(config)));
        }
        if matches!(self.phase, Phase::Listening(_)) {
            lines.push(format!("level: {:.3}", self.shown_level()));
        }
        lines.push(format!("lines: {}", self.subtitles.lines().count()));
        if let Some(problem) = &self.problem {
            lines.push(format!("problem: {problem}"));
        }
        lines.join("\n")
    }

    /// The input level to display: the last one reported, unless reports
    /// have stopped coming.
    fn shown_level(&self) -> f32 {
        match self.level_at.elapsed() < Duration::from_millis(500) {
            true => self.level,
            false => 0.0,
        }
    }

    fn log_dir(&self) -> PathBuf {
        self.config
            .as_ref()
            .ok()
            .and_then(|config| config.log.dir.clone())
            .unwrap_or_else(paths::default_log_dir)
    }

    /// Saves a picture of both windows, into `dir` or a folder beside the
    /// session logs.
    fn screenshots(
        &self,
        ctx: &Context,
        dir: Option<PathBuf>,
        done: impl FnOnce(Result<Vec<PathBuf>, String>) + Send + 'static,
    ) {
        let dir = dir.unwrap_or_else(|| self.log_dir().join("screenshots"));
        let windows = [(ViewportId::ROOT, "overlay"), (controls_id(), "controls")];
        screenshot::capture(ctx, &dir, &windows, done);
    }

    fn profile(&self, config: &Config) -> String {
        match &self.prefs.profile {
            Some(name) if config.profiles.contains_key(name) => name.clone(),
            _ => config.profile.clone(),
        }
    }

    fn start(&mut self, ctx: &Context) {
        // Re-read the file so edits apply without restarting the application.
        self.config = load_config(&self.config_path);
        let mut config = match &self.config {
            Ok(config) => config.clone(),
            Err(reason) => {
                self.problem = Some(reason.clone());
                return;
            }
        };
        if let Some(language) = &self.prefs.language {
            config.source_language = language.clone();
        }
        // The file may now name another audio engine.
        self.refresh_audio_choices();
        if let Some(pick) = self.audio_pick(&config) {
            config.audio = config.audio.with_settings(&pick.settings);
        }
        let profile = self.profile(&config);

        self.problem = None;
        self.log_path = None;
        self.subtitles.clear();
        self.phase = Phase::Loading("시작하는 중…".into());
        let ctx = ctx.clone();
        self.session = Some(Session::start(config, profile, move || {
            ctx.request_repaint_of(ViewportId::ROOT);
            ctx.request_repaint_of(controls_id());
        }));
    }

    fn stop(&mut self) {
        if let Some(session) = &self.session {
            session.stop();
            self.phase = Phase::Stopping;
        }
    }

    fn drain_updates(&mut self) {
        let Some(session) = &self.session else { return };
        let now = Instant::now();
        let mut ended = false;
        for update in session.updates().try_iter() {
            match update {
                Update::Loading(message) => {
                    if !matches!(self.phase, Phase::Stopping) {
                        self.phase = Phase::Loading(message);
                    }
                }
                Update::Listening { source, log } => {
                    self.heard_at = now;
                    self.log_path = log;
                    if !matches!(self.phase, Phase::Stopping) {
                        self.phase = Phase::Listening(source);
                    }
                }
                Update::Pipeline(Event::Error(message)) => self.problem = Some(message),
                Update::Pipeline(Event::Level(peak)) => {
                    // Fall back gradually, so short sounds can be seen.
                    self.level = peak.max(self.level * 0.6);
                    self.level_at = now;
                    if peak >= AUDIBLE {
                        self.heard_at = now;
                    }
                }
                Update::Pipeline(event) => self.subtitles.apply(&event, now),
                Update::Ended(reason) => {
                    if reason.is_some() {
                        self.problem = reason;
                    }
                    ended = true;
                }
            }
        }
        if ended {
            self.session = None;
            self.phase = Phase::Idle;
        }
    }

    /// Keeps the overlay window's size, position and click-through in step
    /// with the preferences.
    fn sync_overlay_window(&mut self, ctx: &Context) {
        let (monitor, outer) = ctx.input(|i| (i.viewport().monitor_size, i.viewport().outer_rect));
        let size = overlay::window_size(&self.prefs);

        if self.prefs.overlay_pos.is_none()
            && let Some(monitor) = monitor
        {
            let pos = [
                (monitor.x - size.x) / 2.0,
                monitor.y - size.y - DEFAULT_BOTTOM_MARGIN,
            ];
            self.prefs.overlay_pos = Some(pos);
            ctx.send_viewport_cmd(ViewportCommand::OuterPosition(pos.into()));
        } else if self.applied_size.is_none()
            && let Some(pos) = self.prefs.overlay_pos
        {
            ctx.send_viewport_cmd(ViewportCommand::OuterPosition(pos.into()));
        }

        if self.applied_size != Some(size) {
            // Grow and shrink upwards: the bottom edge, where text sits, stays put.
            if let (Some(old), Some(pos)) = (self.applied_size, self.prefs.overlay_pos) {
                let moved = [pos[0] + (old.x - size.x) / 2.0, pos[1] + old.y - size.y];
                self.prefs.overlay_pos = Some(moved);
                ctx.send_viewport_cmd(ViewportCommand::OuterPosition(moved.into()));
            }
            ctx.send_viewport_cmd(ViewportCommand::InnerSize(size));
            self.applied_size = Some(size);
        }

        // X11 window managers ignore a stay-on-top request made before the
        // window is on screen, which is when the toolkit makes it. Repeat it
        // on the second frame, by which time the window is mapped.
        self.frames += 1;
        if self.frames == 2 {
            ctx.send_viewport_cmd(ViewportCommand::WindowLevel(WindowLevel::AlwaysOnTop));
        }

        if self.applied_adjusting != Some(self.adjusting) {
            ctx.send_viewport_cmd(ViewportCommand::MousePassthrough(!self.adjusting));
            self.applied_adjusting = Some(self.adjusting);
        } else if self.adjusting
            && let Some(outer) = outer
        {
            // Where the user has dragged it to.
            self.prefs.overlay_pos = Some([outer.min.x, outer.min.y]);
        }
    }

    fn controls(&mut self, ui: &mut Ui) {
        let running = self.session.is_some();
        ui.spacing_mut().item_spacing.y = 8.0;

        ui.horizontal(|ui| {
            let (label, color) = match running {
                false => ("▶  시작", Color32::from_rgb(40, 120, 70)),
                true => ("■  정지", Color32::from_rgb(150, 60, 55)),
            };
            let enabled = !matches!(self.phase, Phase::Stopping) && self.config.is_ok();
            let button = Button::new(RichText::new(label).size(18.0).color(Color32::WHITE))
                .fill(color)
                .min_size([110.0, 36.0].into());
            if ui.add_enabled(enabled, button).clicked() {
                match running {
                    false => self.start(ui.ctx()),
                    true => self.stop(),
                }
            }
            let status = match &self.phase {
                Phase::Idle => RichText::new("대기 중").weak(),
                Phase::Loading(message) => RichText::new(message),
                Phase::Listening(_) => {
                    level_meter(ui, self.shown_level());
                    RichText::new("듣는 중").color(GREEN)
                }
                Phase::Stopping => RichText::new("정지하는 중…").weak(),
            };
            ui.add(Label::new(status).truncate());
        });
        if matches!(self.phase, Phase::Listening(_)) && self.heard_at.elapsed() > QUIET_HINT_AFTER {
            ui.label(
                RichText::new(
                    "지금 들어오는 소리가 없습니다. 영상이 재생 중인데도 그렇다면 \
                     아래 '들을 소리'를 바꿔 보세요.",
                )
                .color(AMBER)
                .small(),
            );
        }
        if matches!(self.phase, Phase::Loading(_)) {
            ui.add(
                egui::ProgressBar::new(0.0)
                    .animate(true)
                    .desired_height(4.0),
            );
        }
        if let Some(problem) = &self.problem {
            ui.colored_label(Color32::from_rgb(240, 120, 110), problem);
        }
        if !self.fonts_ok {
            ui.colored_label(AMBER, fonts::MISSING);
        }

        ui.separator();
        self.session_settings(ui, running);
        ui.separator();
        self.overlay_settings(ui);
        ui.separator();
        self.history(ui);
    }

    /// Choices that take effect at the next start.
    fn session_settings(&mut self, ui: &mut Ui, running: bool) {
        let Ok(config) = &self.config else {
            ui.label("설정 파일을 읽을 수 없습니다. 고친 뒤 다시 시작하세요.");
            if ui.button("설정 파일 열기").clicked() {
                open_config(&self.config_path);
            }
            return;
        };
        let current = self.profile(config);
        let language = self
            .prefs
            .language
            .clone()
            .unwrap_or_else(|| config.source_language.clone());
        let mut chosen_profile = None;
        let mut chosen_language = None;
        // The outer level: whether anything was chosen. The inner: what.
        let mut chosen_audio: Option<Option<AudioPick>> = None;
        let mut refresh_audio = false;

        ui.add_enabled_ui(!running, |ui| {
            egui::Grid::new("session")
                .num_columns(2)
                .spacing([12.0, 8.0])
                .show(ui, |ui| {
                    ui.label("들을 소리");
                    match &self.audio_choices {
                        None => {
                            ui.label(RichText::new(self.audio_label(config)).weak());
                        }
                        Some(Err(reason)) => {
                            ui.horizontal(|ui| {
                                ui.label(RichText::new("장치 목록을 읽지 못했습니다").color(AMBER))
                                    .on_hover_text(reason);
                                refresh_audio |= ui.small_button("다시 시도").clicked();
                            });
                        }
                        Some(Ok(choices)) => {
                            let pick = self.audio_pick(config);
                            let configured = config.audio.has_settings();
                            let (selected, text) = current_audio(choices, pick, configured);
                            let combo = ComboBox::from_id_salt("audio")
                                .selected_text(text)
                                .width(300.0)
                                .truncate()
                                .show_ui(ui, |ui| {
                                    if configured
                                        && ui
                                            .selectable_label(pick.is_none(), CONFIGURED_SOURCE)
                                            .clicked()
                                    {
                                        chosen_audio = Some(None);
                                    }
                                    let mut group = None;
                                    for choice in choices {
                                        if group != Some(choice.kind) {
                                            group = Some(choice.kind);
                                            let heading = match choice.kind {
                                                AudioKind::Output => "컴퓨터에서 나는 소리",
                                                AudioKind::Input => "마이크 · 입력 장치",
                                            };
                                            ui.label(RichText::new(heading).weak().small());
                                        }
                                        let current = selected == Some(choice);
                                        let label = choice_label(choice, true);
                                        if ui.selectable_label(current, label).clicked() {
                                            chosen_audio = Some(Some(AudioPick {
                                                engine: config.audio.engine.clone(),
                                                label: choice_label(choice, false),
                                                settings: choice.settings.clone(),
                                            }));
                                        }
                                    }
                                });
                            // Opening the list is when a newly plugged-in
                            // device should turn up in it.
                            refresh_audio |= combo.response.clicked();
                        }
                    }
                    ui.end_row();

                    ui.label("프로필");
                    ui.horizontal(|ui| {
                        ComboBox::from_id_salt("profile")
                            .selected_text(&current)
                            .show_ui(ui, |ui| {
                                for name in config.profiles.keys() {
                                    if ui.selectable_label(*name == current, name).clicked() {
                                        chosen_profile = Some(name.clone());
                                    }
                                }
                            });
                        let profile = &config.profiles[&current];
                        let translator = profile.translator.as_deref().unwrap_or("번역 없음");
                        ui.label(RichText::new(format!("{} → {translator}", profile.stt)).weak());
                    });
                    ui.end_row();

                    ui.label("음성 언어");
                    ComboBox::from_id_salt("language")
                        .selected_text(language_label(&language))
                        .show_ui(ui, |ui| {
                            let known = LANGUAGES.iter().map(|(code, _)| *code);
                            let extra = (!LANGUAGES.iter().any(|(code, _)| *code == language))
                                .then_some(language.as_str());
                            for code in known.chain(extra) {
                                if ui
                                    .selectable_label(code == language, language_label(code))
                                    .clicked()
                                {
                                    chosen_language = Some(code.to_string());
                                }
                            }
                        });
                    ui.end_row();
                });
        });
        if let Some(description) =
            Some(&config.profiles[&current].description).filter(|text| !text.is_empty())
        {
            ui.label(RichText::new(description).weak().small());
        }

        if chosen_profile.is_some() {
            self.prefs.profile = chosen_profile;
        }
        if chosen_language.is_some() {
            self.prefs.language = chosen_language;
        }
        if let Some(audio) = chosen_audio {
            self.prefs.audio = audio;
        }
        if refresh_audio {
            self.refresh_audio_choices();
        }
    }

    /// Choices that apply immediately.
    fn overlay_settings(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.checkbox(&mut self.prefs.show_overlay, "자막 표시");
            ui.checkbox(&mut self.prefs.show_source, "원문도 표시");
            ui.toggle_value(&mut self.adjusting, "자막 위치 옮기기");
        });
        if self.adjusting {
            ui.label(
                RichText::new("화면의 자막 상자를 끌어서 옮긴 뒤, 버튼을 다시 눌러 고정하세요.")
                    .weak()
                    .small(),
            );
        }
        egui::Grid::new("overlay")
            .num_columns(2)
            .spacing([12.0, 6.0])
            .show(ui, |ui| {
                ui.label("글자 크기");
                ui.add(Slider::new(&mut self.prefs.font_size, 18.0..=72.0).step_by(1.0));
                ui.end_row();
                ui.label("자막 폭");
                ui.add(Slider::new(&mut self.prefs.overlay_width, 400.0..=2400.0).step_by(20.0));
                ui.end_row();
                ui.label("배경 진하기");
                ui.add(Slider::new(&mut self.prefs.background, 0.0..=0.9).step_by(0.05));
                ui.end_row();
                ui.label("줄 수");
                ui.add(Slider::new(&mut self.prefs.max_lines, 1..=4));
                ui.end_row();
                ui.label("표시 시간(초)");
                ui.add(Slider::new(&mut self.prefs.linger_secs, 3.0..=30.0).step_by(1.0));
                ui.end_row();
            });
    }

    fn history(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.label(RichText::new("기록").strong());
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.small_button("설정 파일").clicked() {
                    open_config(&self.config_path);
                }
                if ui.small_button("로그 폴더").clicked() {
                    let dir = match &self.log_path {
                        Some(file) => file.parent().map(Path::to_path_buf),
                        None => None,
                    };
                    open(&dir.unwrap_or_else(|| self.log_dir()));
                }
                if ui
                    .small_button("스크린샷")
                    .on_hover_text("이 창과 자막 창의 모습을 그림 파일로 저장합니다")
                    .clicked()
                {
                    let note = self.shot_note.clone();
                    let ctx = ui.ctx().clone();
                    self.screenshots(ui.ctx(), None, move |outcome| {
                        let folder = |files: &[PathBuf]| {
                            let folder = files.first().and_then(|file| file.parent());
                            folder.map(|dir| dir.display().to_string())
                        };
                        *note.lock() = Some(match outcome {
                            Ok(files) => {
                                format!("스크린샷 저장: {}", folder(&files).unwrap_or_default())
                            }
                            Err(reason) => format!("스크린샷 실패: {reason}"),
                        });
                        ctx.request_repaint_of(controls_id());
                    });
                }
            });
        });
        if let Some(note) = &*self.shot_note.lock() {
            ui.label(RichText::new(note).weak().small());
        }
        if let Some(log) = &self.log_path {
            ui.label(
                RichText::new(format!("저장 위치: {}", log.display()))
                    .weak()
                    .small(),
            );
        }
        ScrollArea::vertical()
            .auto_shrink(false)
            .stick_to_bottom(true)
            .show(ui, |ui| {
                for line in self.subtitles.lines() {
                    let time = line.at.format("%H:%M:%S");
                    ui.label(RichText::new(format!("{time}  {}", line.source)).weak());
                    if !line.translation.is_empty() {
                        ui.label(&line.translation);
                    }
                    ui.add_space(4.0);
                }
                if let Some(interim) = self.subtitles.interim() {
                    ui.label(RichText::new(format!("{interim} …")).weak().italics());
                }
            });
    }
}

impl eframe::App for App {
    fn logic(&mut self, _ctx: &Context, _frame: &mut eframe::Frame) {
        self.state.lock().drain_updates();
    }

    /// Draws the overlay, and says how the controls are to be drawn.
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.serve_remote(&ctx);
        {
            let mut state = self.state.lock();
            state.drain_updates();
            state.sync_overlay_window(&ctx);
            overlay::show(
                ui,
                &state.subtitles,
                &state.prefs,
                state.adjusting,
                Instant::now(),
            );
            if state.session.is_some() {
                // Lines disappear on a timer, not on an event.
                ctx.request_repaint_after(Duration::from_millis(250));
            }
        }

        let controls = ViewportBuilder::default()
            .with_title("Kikoeru")
            .with_app_id("kikoeru")
            .with_inner_size([470.0, 700.0])
            .with_min_inner_size([420.0, 440.0]);
        let state = self.state.clone();
        ctx.show_viewport_deferred(controls_id(), controls, move |ui, _| {
            let ctx = ui.ctx().clone();
            let mut state = state.lock();
            state.drain_updates();
            let before = (
                state.prefs.clone(),
                state.adjusting,
                state.session.is_some(),
            );
            CentralPanel::default().show(ui, |ui| state.controls(ui));
            let after = (&state.prefs, state.adjusting, state.session.is_some());
            if (&before.0, before.1, before.2) != after {
                // The overlay shows these; it would not notice by itself.
                ctx.request_repaint_of(ViewportId::ROOT);
            }
            if state.session.is_some() {
                // The level and the silence hint change with time alone.
                ctx.request_repaint_after(Duration::from_millis(250));
            }
            if ctx.input(|i| i.viewport().close_requested()) {
                // The controls are the application as far as the user can tell.
                ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::Close);
            }
        });
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        eframe::set_value(storage, eframe::APP_KEY, &self.state.lock().prefs);
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [0.0; 4]
    }
}

fn controls_id() -> ViewportId {
    ViewportId::from_hash_of("controls")
}

/// What to call an audio source: within its group of the list (`grouped`),
/// or standing alone.
fn choice_label(choice: &AudioChoice, grouped: bool) -> String {
    let (default, kind) = match choice.kind {
        AudioKind::Output => ("기본 출력 장치", "출력 장치"),
        AudioKind::Input => ("기본 입력 장치", "입력 장치"),
    };
    match (choice.system_default, choice.name.is_empty()) {
        (true, true) => default.to_string(),
        (true, false) => format!("{default} ({})", choice.name),
        (false, _) if grouped => choice.name.clone(),
        (false, _) => format!("{kind}: {}", choice.name),
    }
}

/// Which of `choices` is in effect, and the words for it. Without a pick
/// that is the engine's own default, the default output device, unless the
/// configuration file sets the source itself (`configured`).
fn current_audio<'a>(
    choices: &'a [AudioChoice],
    pick: Option<&AudioPick>,
    configured: bool,
) -> (Option<&'a AudioChoice>, String) {
    let selected = match pick {
        Some(pick) => choices.iter().find(|c| c.settings == pick.settings),
        None if configured => None,
        None => choices
            .iter()
            .find(|c| c.kind == AudioKind::Output && c.system_default),
    };
    let text = match (selected, pick) {
        (Some(choice), _) => choice_label(choice, false),
        // Unplugged, most likely.
        (None, Some(pick)) => format!("{} (연결 안 됨)", pick.label),
        (None, None) => CONFIGURED_SOURCE.to_string(),
    };
    (selected, text)
}

/// A bar showing how loud the input is.
fn level_meter(ui: &mut Ui, level: f32) {
    let (rect, response) = ui.allocate_exact_size([56.0, 10.0].into(), Sense::hover());
    ui.painter()
        .rect_filled(rect, 3.0, ui.visuals().extreme_bg_color);
    // Loudness is heard in ratios: the bar spans 60 dB.
    let decibels = 20.0 * level.max(1e-6).log10();
    let fraction = ((decibels + 60.0) / 60.0).clamp(0.0, 1.0);
    if fraction > 0.0 {
        let mut filled = rect;
        filled.set_width(rect.width() * fraction);
        ui.painter().rect_filled(filled, 3.0, GREEN);
    }
    response.on_hover_text("들어오는 소리의 크기");
}

fn load_config(path: &Path) -> Result<Config, String> {
    Config::load(Some(path)).map_err(|e| format!("{e:#}"))
}

fn language_label(code: &str) -> String {
    LANGUAGES
        .iter()
        .find(|(known, _)| *known == code)
        .map_or_else(|| code.to_string(), |(_, label)| (*label).to_string())
}

/// Opens the user's configuration in their editor, creating it first so there
/// is something to edit.
fn open_config(path: &Path) {
    if !path.exists() {
        let template = "# Kikoeru 설정. 여기 적은 항목만 내장 설정 위에 덮어씁니다.\n\
                        # 내장 설정 전체 보기: kikoeru default-config\n";
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(path, template);
    }
    open(path);
}

/// Shows a folder in the file manager, or a file in whatever the desktop
/// opens it with.
fn open(path: &Path) {
    let _ = std::fs::create_dir_all(if path.extension().is_some() {
        path.parent().unwrap_or(path)
    } else {
        path
    });
    // Explorer opens a file as a double-click on it would, and asks what to
    // open it with if nothing is set for its kind.
    let opener = if cfg!(windows) {
        "explorer"
    } else {
        "xdg-open"
    };
    let _ = std::process::Command::new(opener).arg(path).spawn();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn choice(kind: AudioKind, system_default: bool, name: &str, target: &str) -> AudioChoice {
        AudioChoice {
            kind,
            system_default,
            name: name.into(),
            settings: BTreeMap::from([("target".to_string(), target.to_string())]),
        }
    }

    fn choices() -> Vec<AudioChoice> {
        vec![
            choice(AudioKind::Output, true, "Speakers", ""),
            choice(AudioKind::Output, false, "Speakers", "spk"),
            choice(AudioKind::Input, true, "", "in"),
            choice(AudioKind::Input, false, "Webcam", "cam"),
        ]
    }

    fn pick(target: &str) -> AudioPick {
        AudioPick {
            engine: "pipewire".into(),
            label: "입력 장치: Webcam".into(),
            settings: BTreeMap::from([("target".to_string(), target.to_string())]),
        }
    }

    #[test]
    fn without_a_pick_the_default_output_is_in_effect() {
        let choices = choices();
        let (selected, text) = current_audio(&choices, None, false);
        assert_eq!(selected, Some(&choices[0]));
        assert_eq!(text, "기본 출력 장치 (Speakers)");
    }

    #[test]
    fn a_source_set_in_the_file_is_not_mistaken_for_the_default() {
        let choices = choices();
        let (selected, text) = current_audio(&choices, None, true);
        assert_eq!(selected, None);
        assert_eq!(text, CONFIGURED_SOURCE);
    }

    #[test]
    fn a_pick_is_found_by_its_settings() {
        let choices = choices();
        let (selected, text) = current_audio(&choices, Some(&pick("cam")), true);
        assert_eq!(selected, Some(&choices[3]));
        assert_eq!(text, "입력 장치: Webcam");
    }

    #[test]
    fn an_unplugged_pick_keeps_its_name() {
        let choices = choices();
        let (selected, text) = current_audio(&choices, Some(&pick("gone")), false);
        assert_eq!(selected, None);
        assert_eq!(text, "입력 장치: Webcam (연결 안 됨)");
    }

    #[test]
    fn labels_say_what_the_list_heading_does_not() {
        let choices = choices();
        assert_eq!(choice_label(&choices[1], true), "Speakers");
        assert_eq!(choice_label(&choices[1], false), "출력 장치: Speakers");
        assert_eq!(choice_label(&choices[2], true), "기본 입력 장치");
    }

    #[test]
    fn old_preferences_without_an_audio_source_still_load() {
        let prefs: Prefs = toml::from_str("font_size = 40.0").unwrap();
        assert_eq!(prefs.audio, None);
        assert_eq!(prefs.font_size, 40.0);
    }
}
