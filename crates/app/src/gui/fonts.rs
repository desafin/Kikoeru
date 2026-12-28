//! egui ships Latin fonts only. Subtitles are Korean and Japanese, so CJK
//! fonts from the system are put in front of them.

use std::path::PathBuf;
use std::sync::Arc;

use eframe::egui::{Context, FontData, FontDefinitions, FontFamily};

/// What to tell the user when [`install`] found nothing. In English, which
/// the fonts that are there can show.
#[cfg(not(windows))]
pub const MISSING: &str = "No Korean font was found (install fonts-noto-cjk).";
#[cfg(windows)]
pub const MISSING: &str = "No Korean font (Malgun Gothic) was found.";

/// Makes Korean and Japanese text renderable. Returns `false` if no suitable
/// font was found, in which case such text shows as boxes.
pub fn install(ctx: &Context) -> bool {
    let mut fonts = FontDefinitions::default();
    let mut installed = 0;
    for (path, index) in find() {
        let Ok(bytes) = std::fs::read(&path) else {
            continue;
        };
        let name = format!("system-cjk-{installed}");
        fonts.font_data.insert(
            name.clone(),
            Arc::new(FontData::from_blob(Arc::new(bytes), index)),
        );
        // First for text, so Latin and CJK come from one typeface; last for
        // monospace, as a fallback only. Among themselves they keep the
        // order they were found in.
        fonts
            .families
            .entry(FontFamily::Proportional)
            .or_default()
            .insert(installed, name.clone());
        fonts
            .families
            .entry(FontFamily::Monospace)
            .or_default()
            .push(name);
        installed += 1;
    }
    if installed == 0 {
        return false;
    }
    ctx.set_fonts(fonts);
    true
}

/// The font file (and face within it) the system would use for Korean text.
/// Noto Sans CJK, the usual answer, has the Japanese glyphs as well.
#[cfg(not(windows))]
fn find() -> Vec<(PathBuf, u32)> {
    /// Common locations, tried when fontconfig cannot be asked.
    const FALLBACKS: &[&str] = &[
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/google-noto-cjk/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/truetype/nanum/NanumGothic.ttf",
    ];

    let asked = std::process::Command::new("fc-match")
        .args(["--format", "%{file}\n%{index}", "sans:lang=ko"])
        .output()
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| {
            let text = String::from_utf8(output.stdout).ok()?;
            let (file, index) = text.split_once('\n')?;
            let path = PathBuf::from(file);
            path.is_file()
                .then(|| (path, index.trim().parse().unwrap_or(0)))
        });
    let found = asked.or_else(|| {
        FALLBACKS
            .iter()
            .map(PathBuf::from)
            .find(|path| path.is_file())
            .map(|path| (path, 0))
    });
    found.into_iter().collect()
}

/// The fonts Windows itself shows Korean and Japanese in. Every installation
/// has Malgun Gothic, which is the one for the subtitles. It is not made for
/// Japanese, so the first Japanese font there is goes behind it and supplies
/// what the original text needs beyond it.
#[cfg(windows)]
fn find() -> Vec<(PathBuf, u32)> {
    const KOREAN: &[&str] = &["malgun.ttf"];
    const JAPANESE: &[&str] = &["YuGothR.ttc", "YuGothM.ttc", "meiryo.ttc", "msgothic.ttc"];

    let folder = std::env::var_os("WINDIR")
        .map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from)
        .join("Fonts");
    [KOREAN, JAPANESE]
        .into_iter()
        .filter_map(|files| {
            files
                .iter()
                .map(|file| folder.join(file))
                .find(|path| path.is_file())
        })
        .map(|path| (path, 0))
        .collect()
}
