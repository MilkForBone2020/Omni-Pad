//! The drawing canvas: zoom/pan, showing layers as GPU textures, and pen input.
//!
//! How painting reaches the screen:
//!
//! 1. Each visible layer's current frame is uploaded to the GPU as one texture
//!    (cached; rebuilt only when that image changes).
//! 2. While you paint, the brush engine marks which 128×128 tiles changed. Only those
//!    tiles are re-composited on the CPU and patched into the texture, so painting stays
//!    fast even on a big canvas.
//! 3. When you lift the pen, the stroke becomes an undoable command. The texture already
//!    shows the result, so nothing needs re-uploading.

use std::collections::HashMap;

use egui::{Color32, ColorImage, PointerButton, Pos2, Rect, Sense, TextureHandle, Vec2};
use omni_core::{BlendMode, BrushStroke, Color, Document, Sample, TILE_SIZE};

use crate::app::{OmniPadApp, Tool};

const MIN_ZOOM: f32 = 0.05;
const MAX_ZOOM: f32 = 32.0;
/// Keep at most this many layer textures on the GPU (each is canvas-sized).
const MAX_CACHED_TEXTURES: usize = 24;

/// Which image a texture shows: layer, frame and how it's tinted.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct TexKey {
    layer: usize,
    frame: usize,
    tint: Tint,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Tint {
    None,
    /// Onion skin colour for frames before / after the current one.
    Before,
    After,
}

impl Tint {
    fn rgb(self) -> Option<[f32; 3]> {
        match self {
            Tint::None => None,
            Tint::Before => Some([0.90, 0.27, 0.27]),
            Tint::After => Some([0.24, 0.51, 0.92]),
        }
    }
}

struct CachedTexture {
    handle: TextureHandle,
    /// `RasterImage::generation` the texture was built from.
    generation: u64,
    /// Whether it was uploaded with pixelated (nearest) magnification.
    pixelated: bool,
    last_used: u64,
}

/// A brush or eraser stroke in progress.
struct ActiveStroke {
    engine: BrushStroke,
    layer: usize,
    frame: usize,
    /// True once we've seen pen (touch) events: use their pressure, ignore mouse moves.
    pen: bool,
}

pub struct CanvasState {
    /// Screen pixels per canvas pixel.
    zoom: f32,
    /// Offset of the canvas centre from the panel centre, in screen pixels.
    offset: Vec2,
    needs_fit: bool,
    stroke: Option<ActiveStroke>,
    textures: HashMap<TexKey, CachedTexture>,
    /// Counts repaints, for evicting least-recently-used textures.
    tick: u64,
}

impl Default for CanvasState {
    fn default() -> Self {
        CanvasState {
            zoom: 1.0,
            offset: Vec2::ZERO,
            needs_fit: true,
            stroke: None,
            textures: HashMap::new(),
            tick: 0,
        }
    }
}

impl CanvasState {
    pub fn request_fit(&mut self) {
        self.needs_fit = true;
    }

    pub fn set_zoom_100(&mut self) {
        self.zoom = 1.0;
        self.offset = Vec2::ZERO;
    }

    pub fn zoom(&self) -> f32 {
        self.zoom
    }

    pub fn is_painting(&self) -> bool {
        self.stroke.is_some()
    }

    /// Show pixels as crisp squares when zoomed in, smooth when zoomed out (like Krita).
    fn want_pixelated(&self) -> bool {
        self.zoom >= 2.0
    }

    fn texture_options(pixelated: bool) -> egui::TextureOptions {
        if pixelated {
            egui::TextureOptions {
                magnification: egui::TextureFilter::Nearest,
                ..egui::TextureOptions::LINEAR
            }
        } else {
            egui::TextureOptions::LINEAR
        }
    }

    /// Get (building or refreshing if needed) the texture for a layer's frame.
    fn texture(&mut self, ctx: &egui::Context, doc: &Document, key: TexKey) -> egui::TextureId {
        let image = &doc.layers[key.layer].frames[key.frame].image;
        let pixelated = self.want_pixelated();
        let tick = self.tick;
        if let Some(t) = self.textures.get_mut(&key)
            && t.generation == image.generation()
            && t.pixelated == pixelated
        {
            t.last_used = tick;
            return t.handle.id();
        }

        // (Re)build the whole texture from the image tiles.
        let (w, h) = (doc.width, doc.height);
        let mut px = vec![0u8; (w * h * 4) as usize];
        image.read_rect(0, 0, w, h, &mut px);
        if let Some(rgb) = key.tint.rgb() {
            tint_pixels(&mut px, rgb);
        }
        let color_image = ColorImage::from_rgba_premultiplied([w as usize, h as usize], &px);
        let options = Self::texture_options(pixelated);
        let generation = image.generation();

        if let Some(t) = self.textures.get_mut(&key) {
            t.handle.set(color_image, options);
            t.generation = generation;
            t.pixelated = pixelated;
            t.last_used = tick;
            return t.handle.id();
        }
        let handle = ctx.load_texture(
            format!("layer{}_frame{}", key.layer, key.frame),
            color_image,
            options,
        );
        let id = handle.id();
        self.textures.insert(
            key,
            CachedTexture {
                handle,
                generation,
                pixelated,
                last_used: tick,
            },
        );
        id
    }

    fn evict_old_textures(&mut self) {
        while self.textures.len() > MAX_CACHED_TEXTURES {
            let oldest = self
                .textures
                .iter()
                .min_by_key(|(_, t)| t.last_used)
                .map(|(k, _)| *k);
            match oldest {
                Some(k) => self.textures.remove(&k),
                None => break,
            };
        }
    }

    /// Patch the tiles the active stroke changed into its layer's texture.
    fn upload_stroke_preview(&mut self, doc: &Document) {
        let Some(stroke) = &mut self.stroke else {
            return;
        };
        let key = TexKey {
            layer: stroke.layer,
            frame: stroke.frame,
            tint: Tint::None,
        };
        let Some(tex) = self.textures.get_mut(&key) else {
            return;
        };
        let image = &doc.layers[stroke.layer].frames[stroke.frame].image;
        let options = Self::texture_options(tex.pixelated);
        let (cw, ch) = (doc.width as i32, doc.height as i32);
        let t = TILE_SIZE as i32;

        for coord in stroke.engine.take_dirty_tiles() {
            let (ox, oy) = coord.origin();
            // Part of the tile that's on the canvas.
            let (w, h) = ((cw - ox).min(t), (ch - oy).min(t));
            if ox < 0 || oy < 0 || w <= 0 || h <= 0 {
                continue;
            }
            let tile = stroke.engine.composite_tile(coord, image.tile(coord));
            let mut px = vec![0u8; (w * h * 4) as usize];
            if let Some(tile) = &tile {
                let src = tile.bytes();
                for row in 0..h {
                    let s = (row * t * 4) as usize;
                    let d = (row * w * 4) as usize;
                    px[d..d + (w * 4) as usize].copy_from_slice(&src[s..s + (w * 4) as usize]);
                }
            }
            let patch = ColorImage::from_rgba_premultiplied([w as usize, h as usize], &px);
            tex.handle
                .set_partial([ox as usize, oy as usize], patch, options);
        }
    }
}

/// Recolour premultiplied pixels to a flat tint, keeping their alpha (for onion skins).
fn tint_pixels(px: &mut [u8], rgb: [f32; 3]) {
    for p in px.chunks_exact_mut(4) {
        let a = p[3] as f32;
        p[0] = (rgb[0] * a) as u8;
        p[1] = (rgb[1] * a) as u8;
        p[2] = (rgb[2] * a) as u8;
    }
}

/// Maps between canvas coordinates and screen coordinates.
#[derive(Clone, Copy)]
struct View {
    origin: Pos2, // screen position of canvas (0, 0)
    zoom: f32,
}

impl View {
    fn to_screen(self, x: f32, y: f32) -> Pos2 {
        self.origin + Vec2::new(x, y) * self.zoom
    }

    fn to_canvas(self, p: Pos2) -> (f32, f32) {
        let v = (p - self.origin) / self.zoom;
        (v.x, v.y)
    }
}

fn view_for(state: &CanvasState, panel: Rect, doc_size: Vec2) -> View {
    View {
        origin: panel.center() + state.offset - doc_size * 0.5 * state.zoom,
        zoom: state.zoom,
    }
}

pub fn show(app: &mut OmniPadApp, ui: &mut egui::Ui) {
    let panel = ui.max_rect();
    let response = ui.allocate_rect(panel, Sense::click_and_drag());
    let doc_size = Vec2::new(app.doc.width as f32, app.doc.height as f32);
    app.canvas.tick += 1;

    if app.canvas.needs_fit && panel.width() > 0.0 {
        let z = (panel.width() / doc_size.x).min(panel.height() / doc_size.y) * 0.9;
        app.canvas.zoom = z.clamp(MIN_ZOOM, MAX_ZOOM);
        app.canvas.offset = Vec2::ZERO;
        app.canvas.needs_fit = false;
    }

    handle_view_input(app, ui, &response, panel, doc_size);
    let view = view_for(&app.canvas, panel, doc_size);
    handle_paint_input(app, ui, &response, view);
    paint(app, ui, panel, view);
    app.canvas.evict_old_textures();
}

fn handle_view_input(
    app: &mut OmniPadApp,
    ui: &egui::Ui,
    response: &egui::Response,
    panel: Rect,
    doc_size: Vec2,
) {
    // Pan with middle mouse (or right mouse) drag.
    if response.dragged_by(PointerButton::Middle) || response.dragged_by(PointerButton::Secondary) {
        app.canvas.offset += response.drag_delta();
    }

    // Zoom towards the cursor with the scroll wheel / pinch.
    if let Some(cursor) = response.hover_pos() {
        let (scroll, pinch) = ui.input(|i| (i.smooth_scroll_delta.y, i.zoom_delta()));
        let factor = pinch * (scroll / 400.0).exp();
        if (factor - 1.0).abs() > 1e-4 {
            let before = view_for(&app.canvas, panel, doc_size);
            let (cx, cy) = before.to_canvas(cursor);
            app.canvas.zoom = (app.canvas.zoom * factor).clamp(MIN_ZOOM, MAX_ZOOM);
            // Keep the canvas point under the cursor where it was.
            let after = view_for(&app.canvas, panel, doc_size);
            app.canvas.offset += cursor - after.to_screen(cx, cy);
        }
    }
}

fn handle_paint_input(app: &mut OmniPadApp, ui: &egui::Ui, response: &egui::Response, view: View) {
    // Raw pointer state rather than egui's click/drag detection: drag detection only
    // kicks in after the pointer has moved a little, which would cut off stroke starts.
    let (pressed, down, released, origin, latest, ctrl) = ui.input(|i| {
        (
            i.pointer.primary_pressed(),
            i.pointer.primary_down(),
            i.pointer.primary_released(),
            i.pointer.press_origin(),
            i.pointer.latest_pos(),
            i.modifiers.command,
        )
    });
    let Some(pos) = latest else { return };

    // Ctrl+click picks a colour from the canvas (like Krita).
    if pressed && ctrl && response.contains_pointer() && app.canvas.stroke.is_none() {
        let (x, y) = view.to_canvas(pos);
        if let Some(c) = pick_color(&app.doc, app.current_frame, x, y) {
            app.brush_color = c;
            app.tool = Tool::Brush;
        }
        return;
    }

    // Start a stroke.
    if pressed && !ctrl && app.canvas.stroke.is_none() && response.contains_pointer() {
        let origin = origin.unwrap_or(pos);
        if response.rect.contains(origin) {
            start_stroke(app, ui.ctx(), view.to_canvas(origin));
        }
    }

    let Some(stroke) = &mut app.canvas.stroke else {
        return;
    };

    // Feed every pointer event from this frame to the brush, not just the latest position,
    // so fast strokes keep their shape when the mouse reports faster than we repaint.
    // Pen input arrives as touch events carrying pressure.
    if down || released {
        let events = ui.input(|i| i.events.clone());
        for e in events {
            match e {
                egui::Event::Touch {
                    pos, force, phase, ..
                } if phase != egui::TouchPhase::Cancel => {
                    stroke.pen = true;
                    let (x, y) = view.to_canvas(pos);
                    let pressure = force.unwrap_or(1.0).clamp(0.0, 1.0);
                    stroke.engine.add_sample(Sample::new(x, y, pressure));
                }
                egui::Event::PointerMoved(p) if !stroke.pen => {
                    let (x, y) = view.to_canvas(p);
                    stroke.engine.add_sample(Sample::new(x, y, 1.0));
                }
                _ => {}
            }
        }
        ui.ctx().request_repaint();
    }

    app.canvas.upload_stroke_preview(&app.doc);

    // Finish on release (or if the button came up without us seeing it).
    if released || !down {
        finish_stroke(app);
    }
}

fn start_stroke(app: &mut OmniPadApp, ctx: &egui::Context, (x, y): (f32, f32)) {
    app.playing = false;
    let (settings, mode) = match app.tool {
        Tool::Brush => {
            let c = app.brush_color;
            // egui colours are premultiplied; the brush wants straight alpha.
            let [r, g, b, a] = c.to_srgba_unmultiplied();
            (app.brush.clone(), BlendMode::Paint(Color::rgba(r, g, b, a)))
        }
        Tool::Eraser => (app.eraser.clone(), BlendMode::Erase),
    };
    let mut engine = BrushStroke::new(settings, mode, app.doc.width, app.doc.height);
    engine.add_sample(Sample::new(x, y, 1.0));
    let (layer, frame) = (app.active_layer, app.current_frame);
    // Make sure the layer's texture exists so the preview can be patched into it.
    app.canvas.texture(
        ctx,
        &app.doc,
        TexKey {
            layer,
            frame,
            tint: Tint::None,
        },
    );
    app.canvas.stroke = Some(ActiveStroke {
        engine,
        layer,
        frame,
        pen: false,
    });
    app.canvas.upload_stroke_preview(&app.doc);
}

fn finish_stroke(app: &mut OmniPadApp) {
    let Some(mut stroke) = app.canvas.stroke.take() else {
        return;
    };
    stroke.engine.finish();
    // Push the last bit of the stroke to the screen.
    let (layer, frame) = (stroke.layer, stroke.frame);
    app.canvas.stroke = Some(stroke);
    app.canvas.upload_stroke_preview(&app.doc);
    let stroke = app.canvas.stroke.take().unwrap();

    let image = &app.doc.layers[layer].frames[frame].image;
    let Some(command) = stroke.engine.into_command(layer, frame, image) else {
        return;
    };
    if app.execute(command) {
        // The texture already shows the committed result: just record the new generation
        // so it isn't rebuilt from scratch.
        let generation = app.doc.layers[layer].frames[frame].image.generation();
        let key = TexKey {
            layer,
            frame,
            tint: Tint::None,
        };
        if let Some(t) = app.canvas.textures.get_mut(&key) {
            t.generation = generation;
        }
    }
}

/// The visible colour at a canvas position (all visible layers over the background).
fn pick_color(doc: &Document, frame: usize, x: f32, y: f32) -> Option<Color32> {
    let (px, py) = (x.floor() as i32, y.floor() as i32);
    if px < 0 || py < 0 || px >= doc.width as i32 || py >= doc.height as i32 {
        return None;
    }
    let bg = doc.background;
    let mut out = [bg.r, bg.g, bg.b, 255];
    for layer in doc.layers.iter().filter(|l| l.visible) {
        let p = layer.frames[frame].image.pixel(px, py);
        omni_core::raster::blend_over(&mut out, p.map(|v| v as f32 / 255.0));
    }
    Some(Color32::from_rgb(out[0], out[1], out[2]))
}

// ------------------------------------------------------------------ painting

fn paint(app: &mut OmniPadApp, ui: &egui::Ui, panel: Rect, view: View) {
    let ctx = ui.ctx().clone();
    let painter = ui.painter_at(panel);
    let (w, h) = (app.doc.width as f32, app.doc.height as f32);
    let paper = Rect::from_min_max(view.to_screen(0.0, 0.0), view.to_screen(w, h));
    let bg = app.doc.background;

    // Drop shadow + paper.
    painter.rect_filled(
        paper.translate(Vec2::splat(4.0)),
        0.0,
        Color32::from_black_alpha(90),
    );
    painter.rect_filled(paper, 0.0, Color32::from_rgb(bg.r, bg.g, bg.b));
    let uv = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));

    // Which textures to draw, bottom first: onion skins, then the current frame's layers.
    let mut draws: Vec<(TexKey, f32)> = Vec::new();
    let n = app.doc.frame_count();
    if app.onion.enabled && !app.playing {
        let current = app.current_frame;
        let before = (1..=app.onion.before)
            .rev()
            .filter_map(|d| current.checked_sub(d).map(|f| (f, d, Tint::Before)));
        let after = (1..=app.onion.after)
            .rev()
            .map(|d| (current + d, d, Tint::After))
            .filter(|(f, _, _)| *f < n);
        for (frame, distance, tint) in before.chain(after) {
            let opacity = app.onion.opacity / distance as f32;
            for (li, layer) in app.doc.layers.iter().enumerate() {
                if layer.visible && !layer.frames[frame].image.is_empty() {
                    draws.push((
                        TexKey {
                            layer: li,
                            frame,
                            tint,
                        },
                        opacity,
                    ));
                }
            }
        }
    }
    for (li, layer) in app.doc.layers.iter().enumerate() {
        let painting_here = app
            .canvas
            .stroke
            .as_ref()
            .is_some_and(|s| s.layer == li && s.frame == app.current_frame);
        if layer.visible && (painting_here || !layer.frames[app.current_frame].image.is_empty()) {
            draws.push((
                TexKey {
                    layer: li,
                    frame: app.current_frame,
                    tint: Tint::None,
                },
                1.0,
            ));
        }
    }

    for (key, opacity) in draws {
        let id = app.canvas.texture(&ctx, &app.doc, key);
        let tint = Color32::from_white_alpha((opacity.clamp(0.0, 1.0) * 255.0) as u8);
        painter.image(id, paper, uv, tint);
    }

    // Brush outline under the cursor.
    if let Some(hover) = ctx.pointer_hover_pos().filter(|p| panel.contains(*p)) {
        let size = match app.tool {
            Tool::Brush => app.brush.size,
            Tool::Eraser => app.eraser.size,
        };
        let r = (size * 0.5 * view.zoom).max(1.5);
        painter.circle_stroke(hover, r + 1.0, (1.0, Color32::from_white_alpha(200)));
        painter.circle_stroke(hover, r, (1.0, Color32::from_black_alpha(200)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tint_keeps_alpha() {
        let mut px = [10, 10, 10, 128];
        tint_pixels(&mut px, [1.0, 0.0, 0.0]);
        assert_eq!(px, [128, 0, 0, 128]);
    }

    #[test]
    fn tile_coord_matches_origin() {
        assert_eq!(omni_core::TileCoord::new(2, 1).origin(), (256, 128));
    }
}
