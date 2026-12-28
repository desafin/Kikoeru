//! The words of the interface, in each language it can be shown in.
//!
//! One [`Text`] per language: a sentence that one of them lacks does not
//! compile. What the engines report while they load, their errors and the
//! profile descriptions of the configuration are not written here, and are
//! shown as they come.

use serde::{Deserialize, Serialize};

/// A language the interface can be shown in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum UiLanguage {
    #[serde(rename = "ko")]
    Korean,
    #[serde(rename = "en")]
    English,
}

impl UiLanguage {
    pub const ALL: [Self; 2] = [Self::Korean, Self::English];

    /// What the language calls itself.
    pub fn name(self) -> &'static str {
        match self {
            Self::Korean => "한국어",
            Self::English => "English",
        }
    }

    pub const fn text(self) -> &'static Text {
        match self {
            Self::Korean => &KOREAN,
            Self::English => &ENGLISH,
        }
    }

    /// The language of the desktop where that is Korean, English anywhere
    /// else.
    pub fn of_system() -> Self {
        match system_is_korean() {
            true => Self::Korean,
            false => Self::English,
        }
    }
}

#[cfg(not(windows))]
fn system_is_korean() -> bool {
    // In the order gettext reads them: the first one that is set decides.
    ["LANGUAGE", "LC_ALL", "LC_MESSAGES", "LANG"]
        .into_iter()
        .filter_map(|name| std::env::var(name).ok())
        .find(|locale| !locale.is_empty())
        .is_some_and(|locale| is_korean(&locale))
}

/// Whether a locale such as `ko_KR.UTF-8` is Korean. Of a list such as
/// `ko:en`, which `LANGUAGE` may hold, the first entry counts.
#[cfg(not(windows))]
fn is_korean(locale: &str) -> bool {
    let first = locale.split(':').next().unwrap_or_default();
    let language = first.split(['_', '-', '.', '@']).next().unwrap_or_default();
    language.eq_ignore_ascii_case("ko")
}

#[cfg(windows)]
fn system_is_korean() -> bool {
    use windows_sys::Win32::Globalization::GetUserDefaultUILanguage;

    /// The low ten bits of a language identifier say which language it is;
    /// the rest, which country's.
    const PRIMARY_LANGUAGE: u16 = 0x3ff;
    const LANG_KOREAN: u16 = 0x12;

    // SAFETY: takes nothing and returns a number.
    let language = unsafe { GetUserDefaultUILanguage() };
    language & PRIMARY_LANGUAGE == LANG_KOREAN
}

/// Every sentence of the interface, in one language.
pub struct Text {
    // Beside the button that starts and stops.
    pub start: &'static str,
    pub stop: &'static str,
    pub idle: &'static str,
    pub starting: &'static str,
    pub listening: &'static str,
    pub stopping: &'static str,
    /// Names [`Text::source`], which is where to do something about it.
    pub no_sound: &'static str,
    pub input_level: &'static str,

    // What to listen to, and how.
    pub config_unreadable: &'static str,
    pub open_config: &'static str,
    pub source: &'static str,
    pub no_device_list: &'static str,
    pub retry: &'static str,
    /// The entry that leaves the source to the configuration file.
    pub as_configured: &'static str,
    /// Where the source comes from when the engine has nothing to choose
    /// from. The engine's name follows in brackets.
    pub set_in_file: &'static str,
    pub outputs: &'static str,
    pub inputs: &'static str,
    pub default_output: &'static str,
    pub output: &'static str,
    pub default_input: &'static str,
    pub input: &'static str,
    /// In brackets after the name of a device that is gone.
    pub not_connected: &'static str,
    pub profile: &'static str,
    pub no_translation: &'static str,
    pub spoken_language: &'static str,
    pub detect: &'static str,
    pub english: &'static str,
    pub japanese: &'static str,

    // How the subtitles look.
    pub show_subtitles: &'static str,
    pub show_original: &'static str,
    pub move_subtitles: &'static str,
    pub move_hint: &'static str,
    pub text_size: &'static str,
    pub width: &'static str,
    pub background: &'static str,
    pub lines: &'static str,
    pub linger: &'static str,
    /// Beside the list of the interface's own languages.
    pub menu_language: &'static str,
    /// In the subtitle window while it is being moved and has nothing to show.
    pub placeholder: &'static str,

    // What was said, and the files.
    pub history: &'static str,
    pub config_file: &'static str,
    pub log_folder: &'static str,
    pub screenshot: &'static str,
    pub screenshot_hint: &'static str,
    /// The folder follows after a colon.
    pub screenshot_saved: &'static str,
    /// The reason follows after a colon.
    pub screenshot_failed: &'static str,
    /// The session's log file follows after a colon.
    pub log_saved_to: &'static str,
    /// What a new configuration file starts with.
    pub config_template: &'static str,
}

static KOREAN: Text = Text {
    start: "시작",
    stop: "정지",
    idle: "대기 중",
    starting: "시작하는 중…",
    listening: "듣는 중",
    stopping: "정지하는 중…",
    no_sound: "지금 들어오는 소리가 없습니다. 영상이 재생 중인데도 그렇다면 \
               아래 '들을 소리'를 바꿔 보세요.",
    input_level: "들어오는 소리의 크기",

    config_unreadable: "설정 파일을 읽을 수 없습니다. 고친 뒤 다시 시작하세요.",
    open_config: "설정 파일 열기",
    source: "들을 소리",
    no_device_list: "장치 목록을 읽지 못했습니다",
    retry: "다시 시도",
    as_configured: "설정 파일에 적힌 대로",
    set_in_file: "설정 파일에서 지정",
    outputs: "컴퓨터에서 나는 소리",
    inputs: "마이크 · 입력 장치",
    default_output: "기본 출력 장치",
    output: "출력 장치",
    default_input: "기본 입력 장치",
    input: "입력 장치",
    not_connected: "연결 안 됨",
    profile: "프로필",
    no_translation: "번역 없음",
    spoken_language: "음성 언어",
    detect: "자동 감지",
    english: "영어",
    japanese: "일본어",

    show_subtitles: "자막 표시",
    show_original: "원문도 표시",
    move_subtitles: "자막 위치 옮기기",
    move_hint: "화면의 자막 상자를 끌어서 옮긴 뒤, 버튼을 다시 눌러 고정하세요.",
    text_size: "글자 크기",
    width: "자막 폭",
    background: "배경 진하기",
    lines: "줄 수",
    linger: "표시 시간(초)",
    menu_language: "메뉴 언어",
    placeholder: "자막이 여기에 표시됩니다 · 끌어서 옮기세요",

    history: "기록",
    config_file: "설정 파일",
    log_folder: "로그 폴더",
    screenshot: "스크린샷",
    screenshot_hint: "이 창과 자막 창의 모습을 그림 파일로 저장합니다",
    screenshot_saved: "스크린샷 저장",
    screenshot_failed: "스크린샷 실패",
    log_saved_to: "저장 위치",
    config_template: "# Kikoeru 설정. 여기 적은 항목만 내장 설정 위에 덮어씁니다.\n\
                      # 내장 설정 전체 보기: kikoeru default-config\n",
};

static ENGLISH: Text = Text {
    start: "Start",
    stop: "Stop",
    idle: "Idle",
    starting: "Starting…",
    listening: "Listening",
    stopping: "Stopping…",
    no_sound: "No sound is coming in. If a video is playing all the same, \
               choose another source under \"Listen to\" below.",
    input_level: "How loud the incoming sound is",

    config_unreadable: "The configuration file cannot be read. Correct it, then start Kikoeru \
                        again.",
    open_config: "Open the configuration file",
    source: "Listen to",
    no_device_list: "Could not read the list of devices",
    retry: "Try again",
    as_configured: "As the configuration file says",
    set_in_file: "Set in the configuration file",
    outputs: "What the computer plays",
    inputs: "Microphones · input devices",
    default_output: "Default output device",
    output: "Output device",
    default_input: "Default input device",
    input: "Input device",
    not_connected: "not connected",
    profile: "Profile",
    no_translation: "no translation",
    spoken_language: "Spoken language",
    detect: "Detect",
    english: "English",
    japanese: "Japanese",

    show_subtitles: "Show subtitles",
    show_original: "Show original too",
    move_subtitles: "Move subtitles",
    move_hint: "Drag the subtitle box on the screen to where you want it, then press the button \
                again to fix it there.",
    text_size: "Text size",
    width: "Subtitle width",
    background: "Background opacity",
    lines: "Lines",
    linger: "Seconds on screen",
    menu_language: "Menu language",
    placeholder: "Subtitles appear here · drag to move",

    history: "History",
    config_file: "Configuration file",
    log_folder: "Log folder",
    screenshot: "Screenshot",
    screenshot_hint: "Saves pictures of this window and of the subtitle window",
    screenshot_saved: "Screenshot saved",
    screenshot_failed: "Screenshot failed",
    log_saved_to: "Saving to",
    config_template: "# Kikoeru configuration. Only what is written here replaces the built-in \
                      settings.\n\
                      # To see all of those: kikoeru default-config\n",
};

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(not(windows))]
    #[test]
    fn a_locale_is_korean_by_its_language_alone() {
        for korean in [
            "ko",
            "ko_KR.UTF-8",
            "ko-KR",
            "KO_kr",
            "ko:en_US:en",
            "ko@hangul",
        ] {
            assert!(is_korean(korean), "{korean}");
        }
        for other in ["", "C", "en_US.UTF-8", "en_US:ko", "kok_IN", "ja_JP.UTF-8"] {
            assert!(!is_korean(other), "{other}");
        }
    }

    #[test]
    fn a_saved_language_is_its_short_code() {
        #[derive(Serialize, Deserialize)]
        struct Saved {
            language: UiLanguage,
        }
        for (language, code) in [(UiLanguage::Korean, "ko"), (UiLanguage::English, "en")] {
            let saved = toml::to_string(&Saved { language }).unwrap();
            assert_eq!(saved.trim(), format!("language = \"{code}\""));
            assert_eq!(toml::from_str::<Saved>(&saved).unwrap().language, language);
        }
    }

    #[test]
    fn the_note_about_silence_names_the_setting_it_points_to() {
        for language in UiLanguage::ALL {
            let text = language.text();
            assert!(text.no_sound.contains(text.source), "{}", language.name());
        }
    }
}
