//! The document model: everything that gets saved in a project file.
//!
//! Layout:
//!
//! ```text
//! Document
//!  └─ layers: Vec<Layer>          (index 0 = bottom of the stack)
//!      └─ frames: Vec<Frame>      (every layer has exactly `frame_count()` frames)
//!          └─ image: RasterImage  (sparse 128×128 pixel tiles)
//! ```
//!
//! The UI never mutates a `Document` directly. All edits go through
//! [`crate::command::Command`] so they can be undone, scripted and called by the AI assistant.

use serde::{Deserialize, Serialize};

use crate::raster::RasterImage;

/// Bumped whenever the saved format changes in a way old versions can't read.
pub const FORMAT_VERSION: u32 = 2;

/// An sRGB colour with straight (non-premultiplied) alpha.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Color {
    pub const BLACK: Color = Color::rgb(0, 0, 0);
    pub const WHITE: Color = Color::rgb(255, 255, 255);

    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Color { r, g, b, a: 255 }
    }

    pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Self {
        Color { r, g, b, a }
    }
}

/// The drawing on one layer at one point in time (a "cel" in animation terms).
///
/// The pixels are saved separately as PNG files inside the project archive (see
/// [`crate::io`]), so they're skipped by serde here.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Frame {
    #[serde(skip)]
    pub image: RasterImage,
}

impl Frame {
    pub fn is_empty(&self) -> bool {
        self.image.is_empty()
    }
}

/// A drawing layer. Future layer kinds (vector, rig, 3D plane, audio) will live alongside this.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Layer {
    pub name: String,
    pub visible: bool,
    pub frames: Vec<Frame>,
}

impl Layer {
    pub fn new(name: impl Into<String>, frame_count: usize) -> Self {
        Layer {
            name: name.into(),
            visible: true,
            frames: vec![Frame::default(); frame_count],
        }
    }
}

/// A whole Omni-Pad project.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Document {
    pub format_version: u32,
    /// Canvas size in pixels.
    pub width: u32,
    pub height: u32,
    /// Playback speed in frames per second.
    pub fps: u32,
    pub background: Color,
    pub layers: Vec<Layer>,
}

impl Default for Document {
    fn default() -> Self {
        Document::new(1920, 1080, 12)
    }
}

impl Document {
    /// A new document with one layer and one empty frame.
    pub fn new(width: u32, height: u32, fps: u32) -> Self {
        Document {
            format_version: FORMAT_VERSION,
            width,
            height,
            fps,
            background: Color::WHITE,
            layers: vec![Layer::new("Layer 1", 1)],
        }
    }

    /// Number of frames on the timeline (shared by every layer).
    pub fn frame_count(&self) -> usize {
        self.layers.first().map_or(0, |l| l.frames.len())
    }

    /// Does any layer have drawing on this frame? (Used for timeline markers.)
    pub fn frame_has_content(&self, frame: usize) -> bool {
        self.layers
            .iter()
            .any(|l| l.frames.get(frame).is_some_and(|f| !f.is_empty()))
    }

    /// Make sure invariants hold after loading a file from disk.
    pub fn validate(&mut self) -> Result<(), String> {
        if self.layers.is_empty() {
            return Err("document has no layers".into());
        }
        let n = self.frame_count();
        if n == 0 {
            return Err("document has no frames".into());
        }
        if self.layers.iter().any(|l| l.frames.len() != n) {
            return Err("layers have different frame counts".into());
        }
        if self.width == 0 || self.height == 0 || self.fps == 0 {
            return Err("canvas size and fps must be non-zero".into());
        }
        if self.width > 16384 || self.height > 16384 {
            return Err("canvas is larger than 16384 pixels".into());
        }
        Ok(())
    }
}
