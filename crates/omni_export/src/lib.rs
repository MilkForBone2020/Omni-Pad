//! Rendering frames to images and exporting animations (PNG sequence, GIF).
//!
//! Composites the layers' pixel tiles on the CPU, so exports look the same on every
//! machine and don't depend on the graphics card. MP4 export (via FFmpeg) comes later.

use std::fs::File;
use std::io::{self, BufWriter};
use std::path::{Path, PathBuf};

use omni_core::Document;
use omni_core::raster::{blend_over, unpremultiply};

/// A straight-alpha RGBA8 image.
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

/// Render one frame (background + all visible layers) at `scale` (1.0 = canvas size,
/// below 1.0 shrinks with area averaging so thin lines don't break up).
pub fn render_frame(doc: &Document, frame: usize, scale: f32) -> Image {
    let (w, h) = (doc.width, doc.height);
    let mut out = vec![0u8; (w * h * 4) as usize];

    // Background (opaque, so premultiplied == straight).
    let bg = doc.background;
    for p in out.chunks_exact_mut(4) {
        p.copy_from_slice(&[bg.r, bg.g, bg.b, bg.a]);
    }

    // Layers bottom to top.
    let mut layer_px = vec![0u8; out.len()];
    for layer in doc.layers.iter().filter(|l| l.visible) {
        let Some(f) = layer.frames.get(frame) else {
            continue;
        };
        if f.image.is_empty() {
            continue;
        }
        f.image.read_rect(0, 0, w, h, &mut layer_px);
        for (dst, src) in out.chunks_exact_mut(4).zip(layer_px.chunks_exact(4)) {
            if src[3] == 0 {
                continue;
            }
            let s = [src[0], src[1], src[2], src[3]].map(|v| v as f32 / 255.0);
            blend_over(dst, s);
        }
    }

    let mut image = if (scale - 1.0).abs() < 1e-3 {
        Image {
            width: w,
            height: h,
            pixels: out,
        }
    } else {
        downscale(&out, w, h, scale)
    };
    unpremultiply(&mut image.pixels);
    image
}

/// A small preview of a frame (background + visible layers), as premultiplied RGBA8.
/// Each output pixel averages a 4×4 grid of samples, which is plenty for a thumbnail and
/// far cheaper than compositing the full-size frame.
pub fn render_thumbnail(doc: &Document, frame: usize, w: u32, h: u32) -> Vec<u8> {
    const SAMPLES: u32 = 4;
    let bg = doc.background;
    let (sx, sy) = (doc.width as f32 / w as f32, doc.height as f32 / h as f32);
    let layers: Vec<_> = doc
        .layers
        .iter()
        .filter(|l| l.visible)
        .filter_map(|l| l.frames.get(frame))
        .filter(|f| !f.image.is_empty())
        .map(|f| &f.image)
        .collect();
    let mut out = vec![0u8; (w * h * 4) as usize];
    for y in 0..h {
        for x in 0..w {
            let mut sum = [0u32; 4];
            for j in 0..SAMPLES {
                for i in 0..SAMPLES {
                    let px = ((x as f32 + (i as f32 + 0.5) / SAMPLES as f32) * sx) as i32;
                    let py = ((y as f32 + (j as f32 + 0.5) / SAMPLES as f32) * sy) as i32;
                    let mut c = [bg.r, bg.g, bg.b, 255];
                    for img in &layers {
                        let p = img.pixel(px, py);
                        if p[3] > 0 {
                            blend_over(&mut c, p.map(|v| v as f32 / 255.0));
                        }
                    }
                    for k in 0..4 {
                        sum[k] += c[k] as u32;
                    }
                }
            }
            let n = SAMPLES * SAMPLES;
            let o = ((y * w + x) * 4) as usize;
            for k in 0..4 {
                out[o + k] = ((sum[k] + n / 2) / n) as u8;
            }
        }
    }
    out
}

/// Shrink a premultiplied image by averaging all source pixels under each output pixel.
fn downscale(src: &[u8], w: u32, h: u32, scale: f32) -> Image {
    let scale = scale.clamp(0.01, 1.0);
    let ow = ((w as f32 * scale).round() as u32).max(1);
    let oh = ((h as f32 * scale).round() as u32).max(1);
    let mut out = vec![0u8; (ow * oh * 4) as usize];
    for oy in 0..oh {
        let sy0 = (oy * h / oh) as usize;
        let sy1 = (((oy + 1) * h).div_ceil(oh) as usize).max(sy0 + 1);
        for ox in 0..ow {
            let sx0 = (ox * w / ow) as usize;
            let sx1 = (((ox + 1) * w).div_ceil(ow) as usize).max(sx0 + 1);
            let mut sum = [0u32; 4];
            for sy in sy0..sy1 {
                for sx in sx0..sx1 {
                    let i = (sy * w as usize + sx) * 4;
                    for c in 0..4 {
                        sum[c] += src[i + c] as u32;
                    }
                }
            }
            let n = ((sy1 - sy0) * (sx1 - sx0)) as u32;
            let o = ((oy * ow + ox) * 4) as usize;
            for c in 0..4 {
                out[o + c] = ((sum[c] + n / 2) / n) as u8;
            }
        }
    }
    Image {
        width: ow,
        height: oh,
        pixels: out,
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
        let img = render_frame(doc, i, scale);
        let path = dir.join(format!("{name}_{:04}.png", i + 1));
        let file = BufWriter::new(File::create(&path)?);
        omni_core::io::encode_png(file, img.width, img.height, &img.pixels)?;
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
    let probe = render_frame(doc, 0, scale);
    let (w16, h16) = match (u16::try_from(probe.width), u16::try_from(probe.height)) {
        (Ok(a), Ok(b)) => (a, b),
        _ => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "image is too large for a GIF",
            ));
        }
    };
    // GIF delays are in hundredths of a second.
    let delay = ((100.0 / doc.fps.max(1) as f32).round() as u16).max(1);

    let file = BufWriter::new(File::create(path)?);
    let mut encoder = gif::Encoder::new(file, w16, h16, &[]).map_err(io::Error::other)?;
    encoder
        .set_repeat(gif::Repeat::Infinite)
        .map_err(io::Error::other)?;

    let mut next = Some(probe);
    for i in 0..total {
        let mut img = next.take().unwrap_or_else(|| render_frame(doc, i, scale));
        // speed 10 = good balance of colour quality vs. export time
        let mut frame = gif::Frame::from_rgba_speed(w16, h16, &mut img.pixels, 10);
        frame.delay = delay;
        encoder.write_frame(&frame).map_err(io::Error::other)?;
        progress(i + 1, total);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use omni_core::{BlendMode, BrushSettings, BrushStroke, Color, Command, Sample};

    #[test]
    fn renders_and_exports_gif() {
        let mut doc = Document::new(64, 32, 12);
        let mut stroke = BrushStroke::new(
            BrushSettings {
                size: 6.0,
                hardness: 1.0,
                smoothing: 0.0,
                ..Default::default()
            },
            BlendMode::Paint(Color::rgb(255, 0, 0)),
            64,
            32,
        );
        stroke.add_sample(Sample::new(0.0, 16.0, 1.0));
        stroke.add_sample(Sample::new(64.0, 16.0, 1.0));
        stroke.finish();
        stroke
            .into_command(0, 0, &doc.layers[0].frames[0].image)
            .unwrap()
            .apply(&mut doc)
            .unwrap();
        Command::InsertFrame {
            at: 1,
            cels: vec![],
        }
        .apply(&mut doc)
        .unwrap();

        let img = render_frame(&doc, 0, 1.0);
        let px = |x: u32, y: u32| {
            let i = ((y * img.width + x) * 4) as usize;
            [img.pixels[i], img.pixels[i + 1], img.pixels[i + 2]]
        };
        assert_eq!(px(32, 16), [255, 0, 0]);
        assert_eq!(px(0, 0), [255, 255, 255]);

        let thumb = render_thumbnail(&doc, 0, 16, 8);
        assert_eq!(thumb.len(), 16 * 8 * 4);
        let mid = ((4 * 16 + 8) * 4) as usize;
        assert!(thumb[mid] > 200 && thumb[mid + 1] < 150, "line shows in the thumbnail");

        let half = render_frame(&doc, 0, 0.5);
        assert_eq!((half.width, half.height), (32, 16));

        let path = std::env::temp_dir().join(format!("omnipad-{}.gif", std::process::id()));
        let mut calls = 0;
        export_gif(&doc, &path, 1.0, |_, _| calls += 1).unwrap();
        assert_eq!(calls, 2);
        assert!(std::fs::metadata(&path).unwrap().len() > 0);
        std::fs::remove_file(&path).ok();
    }
}
