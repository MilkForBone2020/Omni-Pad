//! The document model: everything that gets saved in a project file.
//!
//! Layout (v0.1):
//!
//! ```text
//! Document
//!  └─ layers: Vec<Layer>          (index 0 = bottom of the stack)
//!      └─ frames: Vec<Frame>      (every layer has exactly `frame_count()` frames)
//!          └─ strokes: Vec<Stroke> (drawn in order, last on top)
//! ```
//!
//! The UI never mutates a `Document` directly. All edits go through
//! [`crate::command::Command`] so they can be undone, scripted and called by the AI assistant.

use serde::{Deserialize, Serialize};

/// Bumped whenever the saved format changes in a way old versions can't read.
pub const FORMAT_VERSION: u32 = 1;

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

/// A point on a stroke, in canvas pixels (origin top-left).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Point {
    pub x: f32,
    pub y: f32,
    /// Pen pressure 0..=1. Mouse input records 1.0.
    pub pressure: f32,
}

impl Point {
    pub fn new(x: f32, y: f32) -> Self {
        Point {
            x,
            y,
            pressure: 1.0,
        }
    }
}

/// Unique (per document) identifier for a stroke. Stable across undo/redo and save/load.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct StrokeId(pub u64);

/// One continuous pen stroke.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Stroke {
    pub id: StrokeId,
    pub points: Vec<Point>,
    pub color: Color,
    /// Diameter in canvas pixels at pressure 1.0.
    pub width: f32,
}

impl Stroke {
    /// Does any part of this stroke come within `radius` of `(x, y)`?
    /// Used by the stroke eraser and, later, by selection tools.
    pub fn hit_test(&self, x: f32, y: f32, radius: f32) -> bool {
        let reach = radius + self.width * 0.5;
        match self.points.as_slice() {
            [] => false,
            [p] => dist_sq(p.x, p.y, x, y) <= reach * reach,
            pts => pts
                .windows(2)
                .any(|w| dist_to_segment_sq(x, y, w[0], w[1]) <= reach * reach),
        }
    }

    /// Axis-aligned bounds `(min_x, min_y, max_x, max_y)` including the stroke width.
    pub fn bounds(&self) -> Option<(f32, f32, f32, f32)> {
        let first = self.points.first()?;
        let mut b = (first.x, first.y, first.x, first.y);
        for p in &self.points {
            b.0 = b.0.min(p.x);
            b.1 = b.1.min(p.y);
            b.2 = b.2.max(p.x);
            b.3 = b.3.max(p.y);
        }
        let h = self.width * 0.5;
        Some((b.0 - h, b.1 - h, b.2 + h, b.3 + h))
    }
}

fn dist_sq(ax: f32, ay: f32, bx: f32, by: f32) -> f32 {
    (ax - bx).powi(2) + (ay - by).powi(2)
}

fn dist_to_segment_sq(px: f32, py: f32, a: Point, b: Point) -> f32 {
    let (dx, dy) = (b.x - a.x, b.y - a.y);
    let len_sq = dx * dx + dy * dy;
    if len_sq == 0.0 {
        return dist_sq(px, py, a.x, a.y);
    }
    let t = (((px - a.x) * dx + (py - a.y) * dy) / len_sq).clamp(0.0, 1.0);
    dist_sq(px, py, a.x + t * dx, a.y + t * dy)
}

/// The drawing on one layer at one point in time (a "cel" in animation terms).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Frame {
    pub strokes: Vec<Stroke>,
}

impl Frame {
    pub fn is_empty(&self) -> bool {
        self.strokes.is_empty()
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
    /// Next id handed out by [`Document::next_stroke_id`].
    next_stroke_id: u64,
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
            next_stroke_id: 1,
        }
    }

    /// Number of frames on the timeline (shared by every layer).
    pub fn frame_count(&self) -> usize {
        self.layers.first().map_or(0, |l| l.frames.len())
    }

    /// Hand out a fresh, never-used stroke id.
    pub fn next_stroke_id(&mut self) -> StrokeId {
        let id = StrokeId(self.next_stroke_id);
        self.next_stroke_id += 1;
        id
    }

    /// Does any layer have drawing on this frame? (Used for timeline markers.)
    pub fn frame_has_content(&self, frame: usize) -> bool {
        self.layers
            .iter()
            .any(|l| l.frames.get(frame).is_some_and(|f| !f.is_empty()))
    }

    /// Make sure invariants hold after loading a file from disk.
    pub(crate) fn validate(&mut self) -> Result<(), String> {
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
        // Never hand out an id that already exists, even if the file was hand-edited.
        let max_id = self
            .layers
            .iter()
            .flat_map(|l| &l.frames)
            .flat_map(|f| &f.strokes)
            .map(|s| s.id.0)
            .max()
            .unwrap_or(0);
        self.next_stroke_id = self.next_stroke_id.max(max_id + 1);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hit_test_finds_nearby_segment() {
        let s = Stroke {
            id: StrokeId(1),
            points: vec![Point::new(0.0, 0.0), Point::new(100.0, 0.0)],
            color: Color::BLACK,
            width: 2.0,
        };
        assert!(s.hit_test(50.0, 3.0, 2.5));
        assert!(!s.hit_test(50.0, 10.0, 2.5));
        assert!(!s.hit_test(110.0, 0.0, 2.0));
    }
}
