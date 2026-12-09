//! Saving and loading `.omnipad` project files.
//!
//! A project file is a zip archive (the same idea as Krita's `.kra`):
//!
//! ```text
//! mimetype                     "application/x-omnipad"
//! document.json                layers, frames, fps, canvas size... (no pixels)
//! images.json                  which PNG belongs to which layer/frame, and where
//! images/layer0_frame3.png     pixels, cropped to the area that has paint
//! ```
//!
//! You can rename a project to `.zip` and look inside. `format_version` lets newer versions
//! keep reading old files and refuse files from the future with a clear message.

use std::fs::{self, File};
use std::io::{self, BufWriter, Cursor, Read, Write};
use std::path::Path;

use serde::{Deserialize, Serialize};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

use crate::document::{Document, FORMAT_VERSION};
use crate::raster::{RasterImage, premultiply, unpremultiply};

pub const FILE_EXTENSION: &str = "omnipad";
const MIMETYPE: &str = "application/x-omnipad";

#[derive(Serialize, Deserialize)]
struct ImageEntry {
    layer: usize,
    frame: usize,
    /// Position of the PNG's top-left corner on the canvas.
    x: i32,
    y: i32,
    file: String,
}

fn invalid(msg: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg.into())
}

pub fn save(doc: &Document, path: &Path) -> io::Result<()> {
    // Write to a temporary file first, then rename, so a crash mid-save
    // never leaves you with a half-written project.
    let tmp = path.with_extension("omnipad.tmp");
    write_archive(doc, File::create(&tmp)?)?;
    fs::rename(&tmp, path)
}

fn write_archive(doc: &Document, file: File) -> io::Result<()> {
    let mut zip = ZipWriter::new(BufWriter::new(file));
    let deflated = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    // PNGs are already compressed; compressing them again only wastes time.
    let stored = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);

    zip.start_file("mimetype", stored)?;
    zip.write_all(MIMETYPE.as_bytes())?;

    zip.start_file("document.json", deflated)?;
    serde_json::to_writer_pretty(&mut zip, doc)?;

    let mut entries = Vec::new();
    for (li, layer) in doc.layers.iter().enumerate() {
        for (fi, frame) in layer.frames.iter().enumerate() {
            let Some((x, y, w, h)) = crop_to_canvas(&frame.image, doc) else {
                continue;
            };
            let mut pixels = vec![0u8; (w * h * 4) as usize];
            frame.image.read_rect(x, y, w, h, &mut pixels);
            unpremultiply(&mut pixels);

            let name = format!("images/layer{li}_frame{fi}.png");
            zip.start_file(name.as_str(), stored)?;
            encode_png(&mut zip, w, h, &pixels)?;
            entries.push(ImageEntry {
                layer: li,
                frame: fi,
                x,
                y,
                file: name,
            });
        }
    }

    zip.start_file("images.json", deflated)?;
    serde_json::to_writer_pretty(&mut zip, &entries)?;
    zip.finish()?.flush()
}

/// The part of an image's tiles that lies on the canvas.
fn crop_to_canvas(image: &RasterImage, doc: &Document) -> Option<(i32, i32, u32, u32)> {
    let (x, y, w, h) = image.tile_bounds()?;
    let x0 = x.max(0);
    let y0 = y.max(0);
    let x1 = (x + w as i32).min(doc.width as i32);
    let y1 = (y + h as i32).min(doc.height as i32);
    (x1 > x0 && y1 > y0).then(|| (x0, y0, (x1 - x0) as u32, (y1 - y0) as u32))
}

/// Write straight-alpha RGBA8 pixels as a PNG.
pub fn encode_png(out: impl Write, w: u32, h: u32, pixels: &[u8]) -> io::Result<()> {
    let mut encoder = png::Encoder::new(out, w, h);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().map_err(io::Error::other)?;
    writer.write_image_data(pixels).map_err(io::Error::other)?;
    writer.finish().map_err(io::Error::other)
}

/// Read a PNG into straight-alpha RGBA8. Returns (width, height, pixels).
fn decode_png(bytes: &[u8]) -> io::Result<(u32, u32, Vec<u8>)> {
    let mut decoder = png::Decoder::new(Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().map_err(|e| invalid(e.to_string()))?;
    let size = reader
        .output_buffer_size()
        .ok_or_else(|| invalid("image too large"))?;
    let mut buf = vec![0; size];
    let info = reader
        .next_frame(&mut buf)
        .map_err(|e| invalid(e.to_string()))?;
    buf.truncate(info.buffer_size());
    let rgba = match info.color_type {
        png::ColorType::Rgba => buf,
        png::ColorType::Rgb => buf
            .chunks_exact(3)
            .flat_map(|p| [p[0], p[1], p[2], 255])
            .collect(),
        png::ColorType::GrayscaleAlpha => buf
            .chunks_exact(2)
            .flat_map(|p| [p[0], p[0], p[0], p[1]])
            .collect(),
        png::ColorType::Grayscale => buf.iter().flat_map(|&v| [v, v, v, 255]).collect(),
        other => return Err(invalid(format!("unsupported PNG colour type {other:?}"))),
    };
    Ok((info.width, info.height, rgba))
}

pub fn load(path: &Path) -> io::Result<Document> {
    let bytes = fs::read(path)?;
    from_bytes(&bytes)
}

pub fn from_bytes(bytes: &[u8]) -> io::Result<Document> {
    if bytes.first() == Some(&b'{') {
        return Err(invalid(
            "this project was made with Omni-Pad 0.1, which used a different drawing system \
             and can't be opened by this version",
        ));
    }
    let mut zip = ZipArchive::new(Cursor::new(bytes))
        .map_err(|_| invalid("this isn't an Omni-Pad project file"))?;

    let mut doc: Document = serde_json::from_slice(&read_entry(&mut zip, "document.json")?)
        .map_err(|e| invalid(format!("document.json: {e}")))?;
    if doc.format_version > FORMAT_VERSION {
        return Err(invalid(format!(
            "this file was made by a newer version of Omni-Pad (format {}); please update",
            doc.format_version
        )));
    }
    doc.validate().map_err(invalid)?;

    let entries: Vec<ImageEntry> = serde_json::from_slice(&read_entry(&mut zip, "images.json")?)
        .map_err(|e| invalid(format!("images.json: {e}")))?;
    for e in entries {
        let frame = doc
            .layers
            .get_mut(e.layer)
            .and_then(|l| l.frames.get_mut(e.frame))
            .ok_or_else(|| invalid(format!("{} points at a missing layer/frame", e.file)))?;
        let (w, h, mut pixels) = decode_png(&read_entry(&mut zip, &e.file)?)?;
        premultiply(&mut pixels);
        frame.image = RasterImage::from_rect(e.x, e.y, w, h, &pixels);
    }
    doc.format_version = FORMAT_VERSION;
    Ok(doc)
}

fn read_entry(zip: &mut ZipArchive<Cursor<&[u8]>>, name: &str) -> io::Result<Vec<u8>> {
    let mut file = zip
        .by_name(name)
        .map_err(|_| invalid(format!("project file is missing {name}")))?;
    let mut buf = Vec::new();
    file.read_to_end(&mut buf)?;
    Ok(buf)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Command;
    use crate::brush::{BlendMode, BrushSettings, BrushStroke, Sample};
    use crate::document::Color;

    #[test]
    fn save_and_load_round_trip() {
        let mut doc = Document::new(400, 300, 24);
        Command::InsertFrame {
            at: 1,
            cels: vec![],
        }
        .apply(&mut doc)
        .unwrap();
        let mut stroke = BrushStroke::new(
            BrushSettings {
                size: 30.0,
                hardness: 0.3,
                opacity: 0.7,
                ..Default::default()
            },
            BlendMode::Paint(Color::rgb(20, 120, 220)),
            doc.width,
            doc.height,
        );
        for i in 0..30 {
            stroke.add_sample(Sample::new(20.0 + i as f32 * 12.0, 150.0, 1.0));
        }
        stroke.finish();
        stroke
            .into_command(0, 1, &doc.layers[0].frames[1].image)
            .unwrap()
            .apply(&mut doc)
            .unwrap();

        let dir = std::env::temp_dir().join(format!("omnipad-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("test.omnipad");
        save(&doc, &path).unwrap();
        let loaded = load(&path).unwrap();
        fs::remove_dir_all(&dir).ok();

        assert_eq!(loaded.fps, 24);
        assert_eq!(loaded.frame_count(), 2);
        assert!(loaded.layers[0].frames[0].image.is_empty());
        // Soft, translucent pixels survive the premultiply/unpremultiply round trip
        // almost exactly.
        let (a, b) = (
            &doc.layers[0].frames[1].image,
            &loaded.layers[0].frames[1].image,
        );
        for (x, y) in [(200, 150), (200, 140), (200, 136), (60, 160)] {
            let (pa, pb) = (a.pixel(x, y), b.pixel(x, y));
            for i in 0..4 {
                assert!((pa[i] as i32 - pb[i] as i32).abs() <= 2, "{pa:?} vs {pb:?}");
            }
        }
    }

    #[test]
    fn rejects_broken_and_old_files() {
        assert!(from_bytes(b"not a zip").is_err());
        let err = from_bytes(br#"{"format_version":1}"#).unwrap_err();
        assert!(err.to_string().contains("0.1"));
    }
}
