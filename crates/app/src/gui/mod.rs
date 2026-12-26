//! Graphical front end: a subtitle overlay and a control window.
//!
//! The overlay is the application's root window and the controls are a child
//! of it. That order matters: a window that is minimized stops being drawn,
//! and the controls will be minimized while a video plays. The overlay never
//! is.

mod fonts;
mod overlay;

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow};
use eframe::egui::{
    self, Align, Button, CentralPanel, Color32, ComboBox, Context, Label, Layout, RichText,
    ScrollArea, Slider, Ui, ViewportBuilder, ViewportCommand, ViewportId, WindowLevel,
};
use kikoeru_core::config::Config;
use kikoeru_core::event::Event;
use kikoeru_engines::paths;
use serde::{Deserialize, Serialize};
use winit::platform::x11::EventLoopBuilderExtX11;

use crate::session::{Session, Update};
use crate::subtitles::Subtitles;

/// Space left under the overlay when it is first placed.
const DEFAULT_BOTTOM_MARGIN: f32 = 110.0;

const LANGUAGES: &[(&str, &str)] = &[("auto", "자동 감지"), ("en", "영어"), ("ja", "일본어")];

pub fn run(config_path: PathBuf) -> Result<()> {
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
        Box::new(move |cc| Ok(Box::new(App::new(cc, config_path)))),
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
        }
    }
}

enum Phase {
    Idle,
    Loading(String),
    Listening(String),
    Stopping,
}

struct App {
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
    /// Frames drawn so far.
    frames: u64,
    fonts_ok: bool,
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>, config_path: PathBuf) -> Self {
        let fonts_ok = fonts::install(&cc.egui_ctx);
        let prefs: Prefs = cc
            .storage
            .and_then(|storage| eframe::get_value(storage, eframe::APP_KEY))
            .unwrap_or_default();
        Self {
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
        }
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
        let profile = self.profile(&config);

        self.problem = None;
        self.log_path = None;
        self.subtitles.clear();
        self.phase = Phase::Loading("시작하는 중…".into());
        let ctx = ctx.clone();
        self.session = Some(Session::start(config, profile, move || {
            ctx.request_repaint()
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
                    self.log_path = log;
                    if !matches!(self.phase, Phase::Stopping) {
                        self.phase = Phase::Listening(source);
                    }
                }
                Update::Pipeline(Event::Error(message)) => self.problem = Some(message),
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
                Phase::Listening(source) => RichText::new(format!("듣는 중 · {source}"))
                    .color(Color32::from_rgb(120, 200, 140)),
                Phase::Stopping => RichText::new("정지하는 중…").weak(),
            };
            ui.add(Label::new(status).truncate());
        });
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
            ui.colored_label(
                Color32::from_rgb(240, 180, 90),
                "한글 글꼴을 찾지 못했습니다 (fonts-noto-cjk 설치 필요).",
            );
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

        ui.add_enabled_ui(!running, |ui| {
            egui::Grid::new("session")
                .num_columns(2)
                .spacing([12.0, 8.0])
                .show(ui, |ui| {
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
                    open(&dir.unwrap_or_else(paths::default_log_dir));
                }
            });
        });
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
        self.drain_updates();
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.sync_overlay_window(&ctx);

        let now = Instant::now();
        overlay::show(ui, &self.subtitles, &self.prefs, self.adjusting, now);
        if self.session.is_some() {
            // Lines disappear on a timer, not on an event.
            ctx.request_repaint_after(Duration::from_millis(250));
        }

        let controls = ViewportBuilder::default()
            .with_title("Kikoeru")
            .with_app_id("kikoeru")
            .with_inner_size([470.0, 680.0])
            .with_min_inner_size([420.0, 420.0]);
        let close = ctx.show_viewport_immediate(controls_id(), controls, |ui, _| {
            CentralPanel::default().show(ui, |ui| self.controls(ui));
            ui.ctx().input(|i| i.viewport().close_requested())
        });
        if close {
            // The controls are the application as far as the user can tell.
            ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::Close);
        }
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        eframe::set_value(storage, eframe::APP_KEY, &self.prefs);
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [0.0; 4]
    }
}

fn controls_id() -> ViewportId {
    ViewportId::from_hash_of("controls")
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

fn open(path: &Path) {
    let _ = std::fs::create_dir_all(if path.extension().is_some() {
        path.parent().unwrap_or(path)
    } else {
        path
    });
    let _ = std::process::Command::new("xdg-open").arg(path).spawn();
}
