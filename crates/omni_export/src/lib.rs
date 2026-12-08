//! Rendering frames to images and exporting animations (PNG sequence, GIF).
//!
//! Uses tiny-skia, a CPU rasterizer, so exports look the same on every machine and
//! don't depend on the GPU. MP4 export (via FFmpeg) comes in a later milestone.

use std::fs::File;
use std::io::{self, BufWriter};
use std::path::{Path, PathBuf};

use omni_core::{Color, Document, Stroke};
use tiny_skia::{FillRule, LineCap, LineJoin, Paint, PathBuilder, Pixmap, Transform};

/// Render one frame of the document (all visible layers) at `scale` (1.0 = canvas size).
pub fn render_frame(doc: &Document, frame: usize, scale: f32) -> Option<Pixmap> {
    let w = ((doc.width as f32 * scale).round() as u32).max(1);
    let h = ((doc.height as f32 * scale).round() as u32).max(1);
    let mut pixmap = Pixmap::new(w, h)?;
    pixmap.fill(to_skia(doc.background));
    let transform = Transform::from_scale(scale, scale);
    for layer in doc.layers.iter().filter(|l| l.visible) {
        if let Some(f) = layer.frames.get(frame) {
            for stroke in &f.strokes {
                draw_stroke(&mut pixmap, stroke, transform);
            }
        }
    }
    Some(pixmap)
}

fn to_skia(c: Color) -> tiny_skia::Color {
    tiny_skia::Color::from_rgba8(c.r, c.g, c.b, c.a)
}

fn draw_stroke(pixmap: &mut Pixmap, stroke: &Stroke, transform: Transform) {
    let mut paint = Paint::default();
    paint.set_color(to_skia(stroke.color));
    paint.anti_alias = true;

    match stroke.points.as_slice() {
        [] => {}
        [p] => {
            // A single click: draw a dot.
            if let Some(path) = PathBuilder::from_circle(p.x, p.y, stroke.width * 0.5) {
                pixmap.fill_path(&path, &paint, FillRule::Winding, transform, None);
            }
        }
        [first, rest @ ..] => {
            let mut pb = PathBuilder::new();
            pb.move_to(first.x, first.y);
            for p in rest {
                pb.line_to(p.x, p.y);
            }
            if let Some(path) = pb.finish() {
                let style = tiny_skia::Stroke {
                    width: stroke.width,
                    line_cap: LineCap::Round,
                    line_join: LineJoin::Round,
                    ..Default::default()
                };
                pixmap.stroke_path(&path, &paint, &style, transform, None);
            }
        }
    }
}

/// Write every frame as `name_0001.png`, `name_0002.png`, ... into `dir`.
/// Returns the paths written.
pub fn export_png_sequence(
    doc: &Document,
    dir: &Path,
    name: &str,
    scale: f32,
) -> io::Result<Vec<PathBuf>> {
    std::fs::create_dir_all(dir)?;
    let mut written = Vec::new();
    for i in 0..doc.frame_count() {
        let pixmap = render_frame(doc, i, scale).ok_or_else(too_big)?;
        let path = dir.join(format!("{name}_{:04}.png", i + 1));
        pixmap.save_png(&path).map_err(io::Error::other)?;
        written.push(path);
    }
    Ok(written)
}

/// Export the whole timeline as a looping GIF.
/// `progress` is called with (frames done, total) so the UI can show a progress bar.
pub fn export_gif(
    doc: &Document,
    path: &Path,
    scale: f32,
    mut progress: impl FnMut(usize, usize),
) -> io::Result<()> {
    let total = doc.frame_count();
    let first = render_frame(doc, 0, scale).ok_or_else(too_big)?;
    let (w, h) = (first.width(), first.height());
    let (w16, h16) = match (u16::try_from(w), u16::try_from(h)) {
        (Ok(a), Ok(b)) => (a, b),
        _ => return Err(too_big()),
    };
    // GIF delays are in hundredths of a second.
    let delay = ((100.0 / doc.fps.max(1) as f32).round() as u16).max(1);

    let file = BufWriter::new(File::create(path)?);
    let mut encoder = gif::Encoder::new(file, w16, h16, &[]).map_err(io::Error::other)?;
    encoder
        .set_repeat(gif::Repeat::Infinite)
        .map_err(io::Error::other)?;

    let mut next = Some(first);
    for i in 0..total {
        let pixmap = match next.take() {
            Some(p) => p,
            None => render_frame(doc, i, scale).ok_or_else(too_big)?,
        };
        let mut rgba = pixmap.take_demultiplied();
        // speed 10 = good balance of colour quality vs. export time
        let mut frame = gif::Frame::from_rgba_speed(w16, h16, &mut rgba, 10);
        frame.delay = delay;
        encoder.write_frame(&frame).map_err(io::Error::other)?;
        progress(i + 1, total);
    }
    Ok(())
}

fn too_big() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        "image size is too large to export",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use omni_core::{Command, Point};

    #[test]
    fn renders_and_exports_gif() {
        let mut doc = Document::new(64, 32, 12);
        let id = doc.next_stroke_id();
        Command::AddStroke {
            layer: 0,
            frame: 0,
            stroke: Stroke {
                id,
                points: vec![Point::new(0.0, 16.0), Point::new(64.0, 16.0)],
                color: Color::rgb(255, 0, 0),
                width: 4.0,
            },
            index: None,
        }
        .apply(&mut doc)
        .unwrap();
        Command::InsertFrame {
            at: 1,
            cels: vec![],
        }
        .apply(&mut doc)
        .unwrap();

        let px = render_frame(&doc, 0, 1.0).unwrap();
        let mid = px.pixel(32, 16).unwrap().demultiply();
        assert_eq!((mid.red(), mid.green(), mid.blue()), (255, 0, 0));
        let corner = px.pixel(0, 0).unwrap().demultiply();
        assert_eq!((corner.red(), corner.green()), (255, 255));

        let path = std::env::temp_dir().join(format!("omnipad-{}.gif", std::process::id()));
        let mut calls = 0;
        export_gif(&doc, &path, 1.0, |_, _| calls += 1).unwrap();
        assert_eq!(calls, 2);
        assert!(std::fs::metadata(&path).unwrap().len() > 0);
        std::fs::remove_file(&path).ok();
    }
}
