//! The subtitle overlay: text drawn on a transparent window that floats above
//! the video and lets clicks through.

use std::time::{Duration, Instant};

use eframe::egui::text::LayoutJob;
use eframe::egui::{
    Align, Color32, CornerRadius, FontId, Galley, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, Vec2,
    ViewportCommand, vec2,
};
use std::sync::Arc;

use super::Prefs;
use crate::subtitles::Subtitles;

const PADDING: f32 = 14.0;
const TEXT: Color32 = Color32::WHITE;
const SECONDARY: Color32 = Color32::from_rgb(200, 200, 200);
const OUTLINE: Color32 = Color32::BLACK;
/// Original text is this much smaller than the translation.
const SECONDARY_SCALE: f32 = 0.62;

/// Window size for the current preferences: wide enough for a sentence, tall
/// enough for every line that can be on screen at once.
pub fn window_size(prefs: &Prefs) -> Vec2 {
    let per_line = if prefs.show_source {
        1.0 + SECONDARY_SCALE
    } else {
        1.0
    };
    // Room for each line to wrap once, plus the interim line.
    let rows = prefs.max_lines as f32 * per_line * 2.0 + SECONDARY_SCALE;
    vec2(
        prefs.overlay_width,
        rows * prefs.font_size * 1.3 + 2.0 * PADDING,
    )
}

/// Draws the overlay into `ui`, which covers the whole window.
///
/// With `adjusting` the window shows itself and can be dragged; otherwise only
/// the text is visible. `placeholder` stands in while it is dragged with no
/// subtitle to show.
pub fn show(
    ui: &mut Ui,
    subtitles: &Subtitles,
    prefs: &Prefs,
    adjusting: bool,
    placeholder: &str,
    now: Instant,
) {
    let rect = ui.max_rect();
    let painter = ui.painter().clone();

    if adjusting {
        painter.rect_filled(rect, CornerRadius::same(10), Color32::from_black_alpha(150));
        painter.rect_stroke(
            rect.shrink(1.0),
            CornerRadius::same(10),
            Stroke::new(2.0, Color32::from_rgb(120, 170, 255)),
            StrokeKind::Inside,
        );
        if ui
            .interact(rect, ui.scope_id().with("move"), Sense::drag())
            .drag_started()
        {
            ui.ctx().send_viewport_cmd(ViewportCommand::StartDrag);
        }
    }

    let mut blocks: Vec<(String, f32, Color32)> = Vec::new();
    if prefs.show_overlay || adjusting {
        let linger = Duration::from_secs_f32(prefs.linger_secs);
        for line in subtitles.visible(now, prefs.max_lines, linger) {
            if prefs.show_source && line.display() != line.source {
                blocks.push((
                    line.source.clone(),
                    prefs.font_size * SECONDARY_SCALE,
                    SECONDARY,
                ));
            }
            blocks.push((line.display().to_string(), prefs.font_size, TEXT));
        }
        if prefs.show_source
            && let Some(interim) = subtitles.interim()
        {
            blocks.push((
                format!("{interim} …"),
                prefs.font_size * SECONDARY_SCALE,
                SECONDARY,
            ));
        }
    }
    if blocks.is_empty() && adjusting {
        blocks.push((placeholder.to_string(), prefs.font_size, TEXT));
    }

    // Lay out bottom-up; lines that no longer fit the window are left out.
    let wrap = rect.width() - 2.0 * PADDING;
    let mut placed: Vec<(Arc<Galley>, f32, Color32)> = Vec::new();
    let mut bottom = rect.bottom() - PADDING;
    for (text, size, color) in blocks.into_iter().rev() {
        let mut job = LayoutJob::simple(text, FontId::proportional(size), color, wrap);
        job.halign = Align::Center;
        let galley = painter.layout_job(job);
        let top = bottom - galley.size().y;
        if top < rect.top() + PADDING / 2.0 {
            break;
        }
        placed.push((galley, top, color));
        bottom = top - size * 0.12;
    }
    if placed.is_empty() {
        return;
    }

    let center = rect.center().x;
    if prefs.background > 0.0 && !adjusting {
        let mut bounds = Rect::NOTHING;
        for (galley, top, _) in &placed {
            let width = galley.size().x;
            bounds = bounds.union(Rect::from_min_size(
                Pos2::new(center - width / 2.0, *top),
                galley.size(),
            ));
        }
        painter.rect_filled(
            bounds.expand2(vec2(PADDING, PADDING * 0.6)),
            CornerRadius::same(8),
            Color32::from_black_alpha((prefs.background * 255.0) as u8),
        );
    }

    let outline = (prefs.font_size / 16.0).clamp(1.0, 3.0);
    for (galley, top, color) in placed {
        let pos = Pos2::new(center, top);
        for (dx, dy) in [
            (-1, -1),
            (0, -1),
            (1, -1),
            (-1, 0),
            (1, 0),
            (-1, 1),
            (0, 1),
            (1, 1),
        ] {
            let offset = vec2(dx as f32, dy as f32) * outline;
            painter.galley_with_override_text_color(pos + offset, galley.clone(), OUTLINE);
        }
        painter.galley(pos, galley, color);
    }
}
