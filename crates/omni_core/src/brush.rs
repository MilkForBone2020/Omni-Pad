//! The brush engine.
//!
//! Works like Krita's "pixel brush":
//!
//! 1. Pointer samples (position + pen pressure) come in while you drag.
//! 2. Optional smoothing pulls each sample towards the previous one to steady the line.
//! 3. Round "dabs" are stamped along the path, spaced a fraction of the brush diameter
//!    apart, so the stroke is a smooth chain of overlapping circles. No sharp corners.
//! 4. Dabs go into a per-stroke *coverage mask* (0..1 per pixel), not straight onto the
//!    layer. Overlapping dabs inside one stroke therefore don't darken each other: a stroke
//!    at 50% opacity is evenly 50% all the way along.
//! 5. When the stroke ends, the mask is blended onto the layer in one go, producing a
//!    [`Command::PaintTiles`](crate::Command) that can be undone.
//!
//! The eraser is the same engine with "erase" blending: it removes alpha instead of
//! adding colour, so it can soften or rub out part of a line.

use std::collections::{HashMap, HashSet};

use crate::command::Command;
use crate::document::Color;
use crate::raster::{RasterImage, TILE_SIZE, Tile, TileCoord, blend_over};

/// Settings for one brush. The UI keeps one of these for the brush and one for the eraser.
#[derive(Clone, Debug, PartialEq)]
pub struct BrushSettings {
    /// Diameter in canvas pixels at full pressure.
    pub size: f32,
    /// 1.0 = hard edge, 0.0 = soft airbrush falloff.
    pub hardness: f32,
    /// Maximum opacity of the whole stroke (0..1).
    pub opacity: f32,
    /// How quickly overlapping dabs build up towards `opacity` (0..1). Low flow with a soft
    /// brush gives an airbrush feel.
    pub flow: f32,
    /// Distance between dabs as a fraction of the diameter. Smaller = smoother but slower.
    pub spacing: f32,
    /// 0 = raw input, towards 1 = heavier stabilising (lags behind the cursor).
    pub smoothing: f32,
    /// Pen pressure changes size.
    pub pressure_size: bool,
    /// Pen pressure changes opacity.
    pub pressure_opacity: bool,
    /// Size at zero pressure, as a fraction of `size` (only if `pressure_size`).
    pub min_size: f32,
}

impl Default for BrushSettings {
    fn default() -> Self {
        BrushSettings {
            size: 8.0,
            hardness: 0.85,
            opacity: 1.0,
            flow: 1.0,
            spacing: 0.08,
            smoothing: 0.3,
            pressure_size: true,
            pressure_opacity: false,
            min_size: 0.15,
        }
    }
}

/// What a stroke does to the layer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum BlendMode {
    Paint(Color),
    Erase,
}

/// One pointer sample in canvas pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sample {
    pub x: f32,
    pub y: f32,
    /// 0..1. Mouse input uses 1.0.
    pub pressure: f32,
}

impl Sample {
    pub fn new(x: f32, y: f32, pressure: f32) -> Self {
        Sample { x, y, pressure }
    }

    fn lerp(self, other: Sample, t: f32) -> Sample {
        Sample {
            x: self.x + (other.x - self.x) * t,
            y: self.y + (other.y - self.y) * t,
            pressure: self.pressure + (other.pressure - self.pressure) * t,
        }
    }
}

/// Coverage values for one tile of the stroke mask.
type MaskTile = Vec<f32>;

/// A stroke being drawn. Feed it samples, show its preview, then turn it into a command.
pub struct BrushStroke {
    settings: BrushSettings,
    mode: BlendMode,
    /// Canvas size: paint outside it is discarded.
    width: i32,
    height: i32,
    mask: HashMap<TileCoord, MaskTile>,
    /// Tiles changed since the last call to [`BrushStroke::take_dirty_tiles`].
    dirty: HashSet<TileCoord>,
    /// Last point dabs were stamped up to (after smoothing).
    last: Option<Sample>,
    /// Distance still to travel along the path before the next dab.
    until_next_dab: f32,
    /// Most recent raw (unsmoothed) sample, used to catch up when the stroke ends.
    last_raw: Option<Sample>,
}

impl BrushStroke {
    pub fn new(settings: BrushSettings, mode: BlendMode, canvas_w: u32, canvas_h: u32) -> Self {
        BrushStroke {
            settings,
            mode,
            width: canvas_w as i32,
            height: canvas_h as i32,
            mask: HashMap::new(),
            dirty: HashSet::new(),
            last: None,
            until_next_dab: 0.0,
            last_raw: None,
        }
    }

    pub fn mode(&self) -> BlendMode {
        self.mode
    }

    /// Add a pointer sample. Stamps dabs from the previous point to this one.
    pub fn add_sample(&mut self, raw: Sample) {
        self.last_raw = Some(raw);
        let Some(prev) = self.last else {
            // First sample: one dab right where the pen touched down.
            self.stamp(raw);
            self.last = Some(raw);
            self.until_next_dab = self.spacing_at(raw.pressure);
            return;
        };
        // Simple stabiliser: move only part of the way towards the new sample.
        let follow = 1.0 - self.settings.smoothing.clamp(0.0, 0.95);
        let target = prev.lerp(raw, follow);
        self.stamp_segment(prev, target);
        self.last = Some(target);
    }

    /// Finish the stroke: draw the remaining distance to where the pointer actually is,
    /// so smoothing doesn't leave the end of the line short.
    pub fn finish(&mut self) {
        if let (Some(prev), Some(raw)) = (self.last, self.last_raw) {
            self.stamp_segment(prev, raw);
            self.last = Some(raw);
        }
    }

    /// Tiles whose preview changed since last call.
    pub fn take_dirty_tiles(&mut self) -> Vec<TileCoord> {
        self.dirty.drain().collect()
    }

    /// Every tile this stroke has touched.
    pub fn touched_tiles(&self) -> impl Iterator<Item = TileCoord> + '_ {
        self.mask.keys().copied()
    }

    /// The layer tile with this stroke applied, as it should look on screen right now.
    /// `None` means the result is fully transparent.
    pub fn composite_tile(&self, coord: TileCoord, base: Option<&Tile>) -> Option<Tile> {
        let Some(mask) = self.mask.get(&coord) else {
            return base.cloned();
        };
        let mut tile = base.cloned().unwrap_or_else(Tile::transparent);
        let px = tile.bytes_mut();
        let opacity = self.settings.opacity.clamp(0.0, 1.0);
        match self.mode {
            BlendMode::Paint(c) => {
                let ca = c.a as f32 / 255.0;
                let (r, g, b) = (c.r as f32 / 255.0, c.g as f32 / 255.0, c.b as f32 / 255.0);
                for (i, m) in mask.iter().enumerate() {
                    if *m <= 0.0 {
                        continue;
                    }
                    let a = m * opacity * ca;
                    blend_over(&mut px[i * 4..i * 4 + 4], [r * a, g * a, b * a, a]);
                }
            }
            BlendMode::Erase => {
                for (i, m) in mask.iter().enumerate() {
                    if *m <= 0.0 {
                        continue;
                    }
                    let keep = 1.0 - m * opacity;
                    for v in &mut px[i * 4..i * 4 + 4] {
                        *v = (*v as f32 * keep).round() as u8;
                    }
                }
            }
        }
        (!tile.is_transparent()).then_some(tile)
    }

    /// Turn the finished stroke into an undoable command for `layer`/`frame`.
    /// Returns `None` if the stroke didn't touch the canvas.
    pub fn into_command(self, layer: usize, frame: usize, image: &RasterImage) -> Option<Command> {
        if self.mask.is_empty() {
            return None;
        }
        let mut tiles: Vec<_> = self
            .touched_tiles()
            .map(|c| (c, self.composite_tile(c, image.tile(c))))
            .collect();
        tiles.sort_by_key(|(c, _)| *c);
        Some(Command::PaintTiles {
            layer,
            frame,
            erase: self.mode == BlendMode::Erase,
            tiles,
        })
    }

    // ------------------------------------------------------------------ internals

    fn radius_at(&self, pressure: f32) -> f32 {
        let s = &self.settings;
        let scale = if s.pressure_size {
            s.min_size + (1.0 - s.min_size) * pressure.clamp(0.0, 1.0)
        } else {
            1.0
        };
        (s.size * scale * 0.5).max(0.5)
    }

    fn spacing_at(&self, pressure: f32) -> f32 {
        (self.radius_at(pressure) * 2.0 * self.settings.spacing).max(0.5)
    }

    /// Stamp dabs evenly along the line from `a` to `b`, continuing the spacing from the
    /// previous segment so dab density stays even no matter how the input is sampled.
    fn stamp_segment(&mut self, a: Sample, b: Sample) {
        let len = (b.x - a.x).hypot(b.y - a.y);
        if len < 1e-4 {
            return;
        }
        let mut dist = self.until_next_dab;
        while dist <= len {
            let s = a.lerp(b, dist / len);
            self.stamp(s);
            dist += self.spacing_at(s.pressure);
        }
        self.until_next_dab = dist - len;
    }

    /// Stamp one round dab into the coverage mask.
    fn stamp(&mut self, s: Sample) {
        let r = self.radius_at(s.pressure);
        let set = &self.settings;
        let hardness = set.hardness.clamp(0.0, 1.0);
        let flow = set.flow.clamp(0.01, 1.0);
        // Pressure → opacity caps how much coverage this dab can reach.
        let cap = if set.pressure_opacity {
            s.pressure.clamp(0.0, 1.0)
        } else {
            1.0
        };
        // Brushes thinner than 1px get fainter instead of disappearing.
        let thin = (r * 2.0).min(1.0);

        // Pixel bounds of the dab, clipped to the canvas.
        let x0 = ((s.x - r).floor() as i32).max(0);
        let y0 = ((s.y - r).floor() as i32).max(0);
        let x1 = ((s.x + r).ceil() as i32).min(self.width);
        let y1 = ((s.y + r).ceil() as i32).min(self.height);
        if x0 >= x1 || y0 >= y1 {
            return;
        }

        let first = TileCoord::containing(x0, y0);
        let last = TileCoord::containing(x1 - 1, y1 - 1);
        let t = TILE_SIZE as i32;
        for ty in first.y..=last.y {
            for tx in first.x..=last.x {
                let coord = TileCoord::new(tx, ty);
                let (ox, oy) = coord.origin();
                let mask = self
                    .mask
                    .entry(coord)
                    .or_insert_with(|| vec![0.0; (TILE_SIZE * TILE_SIZE) as usize]);
                let mut changed = false;
                for py in y0.max(oy)..y1.min(oy + t) {
                    let dy = py as f32 + 0.5 - s.y;
                    for px in x0.max(ox)..x1.min(ox + t) {
                        let dx = px as f32 + 0.5 - s.x;
                        let a = dab_alpha(dx.hypot(dy), r, hardness) * thin * cap;
                        if a <= 0.0 {
                            continue;
                        }
                        let m = &mut mask[((py - oy) * t + (px - ox)) as usize];
                        // Build up towards `a` at rate `flow`, never exceeding it.
                        let target = *m + (a - *m) * flow;
                        if target > *m {
                            *m = target;
                            changed = true;
                        }
                    }
                }
                if changed {
                    self.dirty.insert(coord);
                }
            }
        }
    }
}

/// Coverage of a round dab at distance `d` from its centre.
fn dab_alpha(d: f32, r: f32, hardness: f32) -> f32 {
    // One pixel of anti-aliasing on the outer edge.
    let edge = (r - d + 0.5).clamp(0.0, 1.0);
    if edge <= 0.0 {
        return 0.0;
    }
    // Width of the soft outer ring. Under a pixel wide, the anti-aliased edge alone
    // already gives the right look, so treat it as a hard brush.
    let soft = r * (1.0 - hardness);
    let inner = r - soft;
    let falloff = if soft < 1.0 || d <= inner {
        1.0
    } else {
        let t = ((d - inner) / soft).clamp(0.0, 1.0);
        1.0 - t * t * (3.0 - 2.0 * t) // smoothstep
    };
    falloff * edge
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::Document;
    use crate::history::History;

    fn hard_brush(size: f32) -> BrushSettings {
        BrushSettings {
            size,
            hardness: 1.0,
            smoothing: 0.0,
            pressure_size: false,
            ..Default::default()
        }
    }

    fn draw_line(doc: &Document, mode: BlendMode, settings: BrushSettings) -> Command {
        let mut stroke = BrushStroke::new(settings, mode, doc.width, doc.height);
        for i in 0..=20 {
            stroke.add_sample(Sample::new(10.0 + i as f32 * 10.0, 50.25, 1.0));
        }
        stroke.finish();
        stroke
            .into_command(0, 0, &doc.layers[0].frames[0].image)
            .unwrap()
    }

    #[test]
    fn paints_a_solid_line_and_undoes() {
        let mut doc = Document::new(300, 100, 12);
        let mut h = History::default();
        let cmd = draw_line(
            &doc,
            BlendMode::Paint(Color::rgb(255, 0, 0)),
            hard_brush(10.0),
        );
        h.execute(&mut doc, cmd).unwrap();
        let img = &doc.layers[0].frames[0].image;
        assert_eq!(
            img.pixel(100, 50),
            [255, 0, 0, 255],
            "middle of the line is solid"
        );
        assert_eq!(
            img.pixel(100, 70),
            [0, 0, 0, 0],
            "outside the line is empty"
        );
        let edge = img.pixel(100, 55);
        assert!(
            edge[3] > 0 && edge[3] < 255,
            "edge is anti-aliased: {edge:?}"
        );

        h.undo(&mut doc);
        assert!(doc.layers[0].frames[0].image.is_empty());
    }

    #[test]
    fn overlapping_dabs_do_not_darken_translucent_strokes() {
        let doc = Document::new(300, 100, 12);
        let settings = BrushSettings {
            opacity: 0.5,
            ..hard_brush(20.0)
        };
        let mut d = doc.clone();
        draw_line(&doc, BlendMode::Paint(Color::BLACK), settings)
            .apply(&mut d)
            .unwrap();
        let img = &d.layers[0].frames[0].image;
        // Every pixel in the core of the line has the same alpha (≈ 50%).
        let alphas: Vec<u8> = (20..200).map(|x| img.pixel(x, 50)[3]).collect();
        assert!(
            alphas.iter().all(|a| (*a as i32 - 128).abs() <= 1),
            "{alphas:?}"
        );
    }

    #[test]
    fn eraser_removes_part_of_a_line() {
        let mut doc = Document::new(300, 100, 12);
        draw_line(&doc, BlendMode::Paint(Color::BLACK), hard_brush(10.0))
            .apply(&mut doc)
            .unwrap();
        // Erase a short vertical stroke through the middle.
        let mut eraser = BrushStroke::new(hard_brush(20.0), BlendMode::Erase, 300, 100);
        eraser.add_sample(Sample::new(100.0, 20.0, 1.0));
        eraser.add_sample(Sample::new(100.0, 80.0, 1.0));
        eraser.finish();
        let cmd = eraser
            .into_command(0, 0, &doc.layers[0].frames[0].image)
            .unwrap();
        cmd.apply(&mut doc).unwrap();
        let img = &doc.layers[0].frames[0].image;
        assert_eq!(img.pixel(100, 50)[3], 0, "erased in the middle");
        assert_eq!(img.pixel(40, 50)[3], 255, "rest of the line survives");
    }

    #[test]
    fn soft_brush_fades_out() {
        assert_eq!(dab_alpha(0.0, 10.0, 0.0), 1.0);
        let mid = dab_alpha(5.0, 10.0, 0.0);
        assert!(mid > 0.2 && mid < 0.8);
        assert_eq!(dab_alpha(11.0, 10.0, 0.0), 0.0);
    }

    #[test]
    fn paint_outside_canvas_is_ignored() {
        let doc = Document::new(100, 100, 12);
        let mut stroke = BrushStroke::new(
            hard_brush(10.0),
            BlendMode::Paint(Color::BLACK),
            doc.width,
            doc.height,
        );
        stroke.add_sample(Sample::new(-50.0, -50.0, 1.0));
        stroke.add_sample(Sample::new(-40.0, -60.0, 1.0));
        stroke.finish();
        assert!(
            stroke
                .into_command(0, 0, &doc.layers[0].frames[0].image)
                .is_none()
        );
    }
}
