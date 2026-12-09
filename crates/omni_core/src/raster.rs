//! Pixel images stored as sparse tiles.
//!
//! A drawing is split into 128×128 tiles. Only tiles that contain paint are stored, so an
//! empty frame costs almost nothing and a frame with a small doodle stays small. This is the
//! same approach Krita uses.
//!
//! Pixels are **premultiplied** RGBA8: the colour channels are already multiplied by alpha.
//! That makes blending simpler (`out = src + dst * (1 - src_alpha)`) and is also what egui
//! expects for textures, so tiles can be uploaded to the GPU as they are.

use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

pub const TILE_SIZE: u32 = 128;
const TILE_PIXELS: usize = (TILE_SIZE * TILE_SIZE) as usize;
pub const TILE_BYTES: usize = TILE_PIXELS * 4;

/// Position of a tile in tile units: tile (1, 0) covers pixels x 128..256, y 0..128.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TileCoord {
    pub x: i32,
    pub y: i32,
}

impl TileCoord {
    pub fn new(x: i32, y: i32) -> Self {
        TileCoord { x, y }
    }

    /// Top-left pixel of this tile.
    pub fn origin(self) -> (i32, i32) {
        (self.x * TILE_SIZE as i32, self.y * TILE_SIZE as i32)
    }

    /// The tile containing pixel (px, py).
    pub fn containing(px: i32, py: i32) -> Self {
        TileCoord {
            x: px.div_euclid(TILE_SIZE as i32),
            y: py.div_euclid(TILE_SIZE as i32),
        }
    }
}

/// One 128×128 block of premultiplied RGBA8 pixels.
///
/// The pixel data sits behind an `Arc`, so copying a tile (for undo, or when duplicating a
/// frame) is free until one of the copies is painted on (copy-on-write).
#[derive(Clone, PartialEq, Eq)]
pub struct Tile(Arc<Vec<u8>>);

impl Tile {
    pub fn transparent() -> Self {
        Tile(Arc::new(vec![0; TILE_BYTES]))
    }

    pub fn from_bytes(bytes: Vec<u8>) -> Self {
        assert_eq!(bytes.len(), TILE_BYTES, "tile must be {TILE_BYTES} bytes");
        Tile(Arc::new(bytes))
    }

    pub fn bytes(&self) -> &[u8] {
        &self.0
    }

    /// Mutable access. Copies the pixels first if another tile shares them.
    pub fn bytes_mut(&mut self) -> &mut [u8] {
        Arc::make_mut(&mut self.0).as_mut_slice()
    }

    /// True if every pixel is fully transparent.
    pub fn is_transparent(&self) -> bool {
        self.0.chunks_exact(4).all(|p| p[3] == 0)
    }

    /// Premultiplied RGBA of the pixel at (x, y) inside the tile.
    pub fn pixel(&self, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * TILE_SIZE + x) * 4) as usize;
        [self.0[i], self.0[i + 1], self.0[i + 2], self.0[i + 3]]
    }
}

impl fmt::Debug for Tile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Tile(..)")
    }
}

/// Every change to any image gets a new number from here, so a texture cache can tell
/// whether its copy of an image is still current just by comparing two numbers.
static NEXT_GENERATION: AtomicU64 = AtomicU64::new(1);

fn next_generation() -> u64 {
    NEXT_GENERATION.fetch_add(1, Ordering::Relaxed)
}

/// A sparse, tiled pixel image of unlimited size.
#[derive(Clone)]
pub struct RasterImage {
    tiles: HashMap<TileCoord, Tile>,
    /// Changes whenever the pixels change. Clones share it (they have the same pixels).
    generation: u64,
}

impl Default for RasterImage {
    fn default() -> Self {
        RasterImage {
            tiles: HashMap::new(),
            generation: next_generation(),
        }
    }
}

impl PartialEq for RasterImage {
    /// Compares pixels only (not the generation number).
    fn eq(&self, other: &Self) -> bool {
        self.tiles == other.tiles
    }
}

impl fmt::Debug for RasterImage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "RasterImage({} tiles)", self.tiles.len())
    }
}

impl RasterImage {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_empty(&self) -> bool {
        self.tiles.is_empty()
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn tile(&self, coord: TileCoord) -> Option<&Tile> {
        self.tiles.get(&coord)
    }

    pub fn tiles(&self) -> impl Iterator<Item = (TileCoord, &Tile)> {
        self.tiles.iter().map(|(c, t)| (*c, t))
    }

    pub fn tile_count(&self) -> usize {
        self.tiles.len()
    }

    /// Replace a tile (or remove it with `None`) and return what was there before.
    /// Fully transparent tiles are dropped rather than stored.
    pub fn set_tile(&mut self, coord: TileCoord, tile: Option<Tile>) -> Option<Tile> {
        self.generation = next_generation();
        match tile.filter(|t| !t.is_transparent()) {
            Some(t) => self.tiles.insert(coord, t),
            None => self.tiles.remove(&coord),
        }
    }

    /// Premultiplied RGBA of one pixel (transparent outside stored tiles).
    pub fn pixel(&self, x: i32, y: i32) -> [u8; 4] {
        let c = TileCoord::containing(x, y);
        let (ox, oy) = c.origin();
        self.tiles
            .get(&c)
            .map_or([0; 4], |t| t.pixel((x - ox) as u32, (y - oy) as u32))
    }

    /// Copy a rectangle of pixels into `out` (premultiplied RGBA8, row-major, `w * h * 4`
    /// bytes). Areas without tiles come out transparent.
    pub fn read_rect(&self, x0: i32, y0: i32, w: u32, h: u32, out: &mut [u8]) {
        assert_eq!(out.len(), (w * h * 4) as usize);
        out.fill(0);
        if w == 0 || h == 0 {
            return;
        }
        let (x1, y1) = (x0 + w as i32, y0 + h as i32);
        let first = TileCoord::containing(x0, y0);
        let last = TileCoord::containing(x1 - 1, y1 - 1);
        for ty in first.y..=last.y {
            for tx in first.x..=last.x {
                let Some(tile) = self.tiles.get(&TileCoord::new(tx, ty)) else {
                    continue;
                };
                let (ox, oy) = TileCoord::new(tx, ty).origin();
                // Overlap between this tile and the requested rectangle.
                let sx0 = x0.max(ox);
                let sy0 = y0.max(oy);
                let sx1 = x1.min(ox + TILE_SIZE as i32);
                let sy1 = y1.min(oy + TILE_SIZE as i32);
                let row_bytes = ((sx1 - sx0) * 4) as usize;
                for y in sy0..sy1 {
                    let src = (((y - oy) * TILE_SIZE as i32 + (sx0 - ox)) * 4) as usize;
                    let dst = (((y - y0) * w as i32 + (sx0 - x0)) * 4) as usize;
                    out[dst..dst + row_bytes].copy_from_slice(&tile.bytes()[src..src + row_bytes]);
                }
            }
        }
    }

    /// Build an image from a rectangle of premultiplied pixels placed at (x0, y0).
    pub fn from_rect(x0: i32, y0: i32, w: u32, h: u32, pixels: &[u8]) -> Self {
        assert_eq!(pixels.len(), (w * h * 4) as usize);
        let mut img = RasterImage::new();
        if w == 0 || h == 0 {
            return img;
        }
        let first = TileCoord::containing(x0, y0);
        let last = TileCoord::containing(x0 + w as i32 - 1, y0 + h as i32 - 1);
        for ty in first.y..=last.y {
            for tx in first.x..=last.x {
                let coord = TileCoord::new(tx, ty);
                let (ox, oy) = coord.origin();
                let mut tile = vec![0u8; TILE_BYTES];
                let sx0 = x0.max(ox);
                let sy0 = y0.max(oy);
                let sx1 = (x0 + w as i32).min(ox + TILE_SIZE as i32);
                let sy1 = (y0 + h as i32).min(oy + TILE_SIZE as i32);
                let row_bytes = ((sx1 - sx0) * 4) as usize;
                for y in sy0..sy1 {
                    let src = (((y - y0) * w as i32 + (sx0 - x0)) * 4) as usize;
                    let dst = (((y - oy) * TILE_SIZE as i32 + (sx0 - ox)) * 4) as usize;
                    tile[dst..dst + row_bytes].copy_from_slice(&pixels[src..src + row_bytes]);
                }
                img.set_tile(coord, Some(Tile::from_bytes(tile)));
            }
        }
        img
    }

    /// Pixel bounds `(x, y, w, h)` covered by stored tiles, or `None` if empty.
    pub fn tile_bounds(&self) -> Option<(i32, i32, u32, u32)> {
        let mut it = self.tiles.keys();
        let first = it.next()?;
        let (mut min_x, mut min_y, mut max_x, mut max_y) = (first.x, first.y, first.x, first.y);
        for c in it {
            min_x = min_x.min(c.x);
            min_y = min_y.min(c.y);
            max_x = max_x.max(c.x);
            max_y = max_y.max(c.y);
        }
        let t = TILE_SIZE as i32;
        Some((
            min_x * t,
            min_y * t,
            ((max_x - min_x + 1) * t) as u32,
            ((max_y - min_y + 1) * t) as u32,
        ))
    }
}

/// Premultiplied "source over destination" for one RGBA8 pixel.
#[inline]
pub fn blend_over(dst: &mut [u8], src: [f32; 4]) {
    let inv = 1.0 - src[3];
    for i in 0..4 {
        dst[i] = (src[i] * 255.0 + dst[i] as f32 * inv)
            .round()
            .clamp(0.0, 255.0) as u8;
    }
}

/// Convert premultiplied RGBA8 to straight alpha (for PNG/GIF files).
pub fn unpremultiply(px: &mut [u8]) {
    for p in px.chunks_exact_mut(4) {
        let a = p[3] as u32;
        if a == 0 {
            p[..3].fill(0);
        } else if a < 255 {
            for c in &mut p[..3] {
                *c = ((*c as u32 * 255 + a / 2) / a).min(255) as u8;
            }
        }
    }
}

/// Convert straight-alpha RGBA8 to premultiplied.
pub fn premultiply(px: &mut [u8]) {
    for p in px.chunks_exact_mut(4) {
        let a = p[3] as u32;
        if a < 255 {
            for c in &mut p[..3] {
                *c = ((*c as u32 * a + 127) / 255) as u8;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rect_round_trip_across_tiles() {
        // A 300×10 strip crossing three tiles, starting at a negative x.
        let (w, h) = (300u32, 10u32);
        let pixels: Vec<u8> = (0..w * h)
            .flat_map(|i| [(i % 251) as u8, 0, 0, 255])
            .collect();
        let img = RasterImage::from_rect(-20, 5, w, h, &pixels);
        assert_eq!(img.tile_count(), 4); // x tiles -1, 0, 1, 2
        let mut out = vec![0; pixels.len()];
        img.read_rect(-20, 5, w, h, &mut out);
        assert_eq!(out, pixels);
        assert_eq!(img.pixel(-20, 5), [0, 0, 0, 255]);
        assert_eq!(img.pixel(-20, 4), [0, 0, 0, 0]);
    }

    #[test]
    fn transparent_tiles_are_not_stored() {
        let mut img = RasterImage::new();
        let g = img.generation();
        img.set_tile(TileCoord::new(0, 0), Some(Tile::transparent()));
        assert!(img.is_empty());
        assert_ne!(img.generation(), g, "any edit changes the generation");
    }

    #[test]
    fn premultiply_round_trip_is_close() {
        let mut px = [200, 100, 50, 128];
        premultiply(&mut px);
        unpremultiply(&mut px);
        for (a, b) in px.iter().zip([200u8, 100, 50, 128]) {
            assert!((*a as i32 - b as i32).abs() <= 2);
        }
    }
}
