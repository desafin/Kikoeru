//! Pictures of the program's own windows: for bug reports, and for checking
//! the interface without looking at the screen.
//!
//! Only our windows can be captured. What is behind the transparent overlay
//! belongs to other programs, so the overlay's picture keeps its transparency.

use std::fs::File;
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context as _, Result};
use eframe::egui::mutex::Mutex;
use eframe::egui::{ColorImage, Context, ScreenshotCallback, ViewportCommand, ViewportId};

type Done = Box<dyn FnOnce(Result<Vec<PathBuf>, String>) + Send>;

/// The pictures of one request, which arrive one window at a time.
struct Batch {
    waiting_for: usize,
    files: Vec<PathBuf>,
    problem: Option<String>,
    done: Option<Done>,
}

/// Saves a picture of each of `windows` (a window and a word for its file
/// name) into `dir`. `done` receives the files written, or why one could not
/// be; if a window never gets painted it is dropped without being called.
pub fn capture(
    ctx: &Context,
    dir: &Path,
    windows: &[(ViewportId, &str)],
    done: impl FnOnce(Result<Vec<PathBuf>, String>) + Send + 'static,
) {
    if let Err(e) = std::fs::create_dir_all(dir) {
        done(Err(format!("cannot create {}: {e}", dir.display())));
        return;
    }
    let stamp = chrono::Local::now().format("%Y-%m-%d_%H-%M-%S%.3f");
    let batch = Arc::new(Mutex::new(Batch {
        waiting_for: windows.len(),
        files: Vec::new(),
        problem: None,
        done: Some(Box::new(done)),
    }));
    for (window, name) in windows {
        let path = dir.join(format!("kikoeru_{stamp}_{name}.png"));
        let batch = batch.clone();
        let received = ScreenshotCallback::new(move |image| {
            let outcome = save(&path, &image);
            let mut batch = batch.lock();
            match outcome {
                Ok(()) => batch.files.push(path),
                Err(e) => batch.problem = Some(format!("{e:#}")),
            }
            batch.waiting_for -= 1;
            if batch.waiting_for == 0
                && let Some(done) = batch.done.take()
            {
                // Windows are painted in no particular order.
                batch.files.sort();
                done(match batch.problem.take() {
                    Some(problem) => Err(problem),
                    None => Ok(std::mem::take(&mut batch.files)),
                });
            }
        });
        ctx.send_viewport_cmd_to(*window, ViewportCommand::Screenshot(received));
    }
}

fn save(path: &Path, image: &ColorImage) -> Result<()> {
    // The renderer's colours carry their transparency multiplied in; PNG
    // stores them separately.
    let pixels: Vec<u8> = image
        .pixels()
        .iter()
        .flat_map(|pixel| pixel.to_srgba_unmultiplied())
        .collect();
    let file = File::create(path).with_context(|| format!("cannot write {}", path.display()))?;
    let mut encoder = png::Encoder::new(
        BufWriter::new(file),
        image.width() as u32,
        image.height() as u32,
    );
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header()?;
    writer.write_image_data(&pixels)?;
    writer.finish()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use eframe::egui::Color32;

    use super::*;

    #[test]
    fn saved_picture_reads_back_with_separate_transparency() {
        let half_white = Color32::from_rgba_unmultiplied(255, 255, 255, 128);
        let image = ColorImage::new([2, 1], vec![Color32::from_rgb(10, 20, 30), half_white]);
        let path = std::env::temp_dir().join(format!("kikoeru-test-{}.png", std::process::id()));
        save(&path, &image).unwrap();

        let decoder = png::Decoder::new(std::io::BufReader::new(File::open(&path).unwrap()));
        let mut reader = decoder.read_info().unwrap();
        let mut pixels = vec![0; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut pixels).unwrap();
        std::fs::remove_file(&path).unwrap();

        assert_eq!((info.width, info.height), (2, 1));
        assert_eq!(&pixels[..4], [10, 20, 30, 255]);
        // Not the darkened value the renderer holds.
        assert_eq!(&pixels[4..8], [255, 255, 255, 128]);
    }
}
