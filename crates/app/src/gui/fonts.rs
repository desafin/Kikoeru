//! egui ships Latin fonts only. Subtitles are Korean and Japanese, so a CJK
//! font from the system is put in front of them.

use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;

use eframe::egui::{Context, FontData, FontDefinitions, FontFamily};

const NAME: &str = "system-cjk";

/// Common locations, tried when fontconfig cannot be asked.
const FALLBACKS: &[&str] = &[
    "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
    "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
    "/usr/share/fonts/google-noto-cjk/NotoSansCJK-Regular.ttc",
    "/usr/share/fonts/truetype/nanum/NanumGothic.ttf",
];

/// Makes Korean and Japanese text renderable. Returns `false` if no suitable
/// font was found, in which case such text shows as boxes.
pub fn install(ctx: &Context) -> bool {
    let Some((path, index)) = find() else {
        return false;
    };
    let Ok(bytes) = std::fs::read(&path) else {
        return false;
    };

    let mut fonts = FontDefinitions::default();
    fonts.font_data.insert(
        NAME.to_string(),
        Arc::new(FontData::from_blob(Arc::new(bytes), index)),
    );
    // First for text, so Latin and CJK come from one typeface; last for
    // monospace, as a fallback only.
    fonts
        .families
        .entry(FontFamily::Proportional)
        .or_default()
        .insert(0, NAME.to_string());
    fonts
        .families
        .entry(FontFamily::Monospace)
        .or_default()
        .push(NAME.to_string());
    ctx.set_fonts(fonts);
    true
}

/// The font file (and face within it) the system would use for Korean text.
fn find() -> Option<(PathBuf, u32)> {
    let asked = Command::new("fc-match")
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
    asked.or_else(|| {
        FALLBACKS
            .iter()
            .map(PathBuf::from)
            .find(|path| path.is_file())
            .map(|path| (path, 0))
    })
}
