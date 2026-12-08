//! The drawing canvas: view transform (zoom/pan), rendering strokes and pen input.
//!
//! v0.1 draws strokes with egui's painter. The real brush engine (textured brushes,
//! pressure-varying width, raster layers) moves to a dedicated wgpu renderer in a later
//! milestone; the document model already stores pressure per point for that.

use std::collections::HashSet;

use egui::{Color32, PointerButton, Pos2, Rect, Sense, Vec2};
use omni_core::{Command, Point, Stroke, StrokeId};

use crate::app::{OmniPadApp, Tool};

const MIN_ZOOM: f32 = 0.05;
const MAX_ZOOM: f32 = 32.0;

pub struct CanvasState {
    /// Screen pixels per canvas pixel.
    zoom: f32,
    /// Offset of the canvas centre from the panel centre, in screen pixels.
    offset: Vec2,
    needs_fit: bool,
    /// Stroke currently being drawn (canvas coordinates).
    live_stroke: Option<Vec<Point>>,
    /// Strokes touched by the eraser during the current drag; removed on release.
    erasing: HashSet<StrokeId>,
    /// Last eraser position, so fast moves still erase everything in between.
    last_erase: Option<(f32, f32)>,
    /// A brush/eraser gesture is in progress (primary button held on the canvas).
    gesture_active: bool,
}

impl Default for CanvasState {
    fn default() -> Self {
        CanvasState {
            zoom: 1.0,
            offset: Vec2::ZERO,
            needs_fit: true,
            live_stroke: None,
            erasing: HashSet::new(),
            last_erase: None,
            gesture_active: false,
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

    if app.canvas.needs_fit && panel.width() > 0.0 {
        let z = (panel.width() / doc_size.x).min(panel.height() / doc_size.y) * 0.9;
        app.canvas.zoom = z.clamp(MIN_ZOOM, MAX_ZOOM);
        app.canvas.offset = Vec2::ZERO;
        app.canvas.needs_fit = false;
    }

    handle_view_input(app, ui, &response, panel, doc_size);
    let view = view_for(&app.canvas, panel, doc_size);
    handle_draw_input(app, ui, &response, view);

    paint(app, ui, panel, view);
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

fn handle_draw_input(app: &mut OmniPadApp, ui: &egui::Ui, response: &egui::Response, view: View) {
    // Raw pointer state rather than egui's click/drag detection: drag detection only kicks
    // in after the pointer has moved a little, which would cut off the start of strokes.
    let (pressed, down, released, origin, latest) = ui.input(|i| {
        (
            i.pointer.primary_pressed(),
            i.pointer.primary_down(),
            i.pointer.primary_released(),
            i.pointer.press_origin(),
            i.pointer.latest_pos(),
        )
    });
    let Some(pos) = latest else { return };
    let (x, y) = view.to_canvas(pos);

    if pressed && !app.canvas.gesture_active && response.contains_pointer() {
        let origin = origin.unwrap_or(pos);
        if response.rect.contains(origin) {
            app.playing = false;
            app.canvas.gesture_active = true;
            let (ox, oy) = view.to_canvas(origin);
            match app.tool {
                Tool::Brush => app.canvas.live_stroke = Some(vec![Point::new(ox, oy)]),
                Tool::Eraser => {
                    app.canvas.erasing.clear();
                    app.canvas.last_erase = Some((ox, oy));
                }
            }
        }
    }

    let primary_down = app.canvas.gesture_active && (down || released);
    if primary_down {
        // Use every pointer event from this frame, not just the latest position, so fast
        // strokes keep their shape even when the mouse reports faster than we repaint.
        let mut samples: Vec<(f32, f32)> = ui.input(|i| {
            i.events
                .iter()
                .filter_map(|e| match e {
                    egui::Event::PointerMoved(p) => Some(view.to_canvas(*p)),
                    _ => None,
                })
                .collect()
        });
        samples.push((x, y));

        match app.tool {
            Tool::Brush => {
                if let Some(points) = &mut app.canvas.live_stroke {
                    // Skip tiny moves so strokes don't store thousands of duplicate points.
                    let min_step = 0.75 / view.zoom;
                    for (sx, sy) in samples {
                        let last = points.last().copied();
                        if last.is_none_or(|l| (l.x - sx).hypot(l.y - sy) >= min_step) {
                            points.push(Point::new(sx, sy));
                        }
                    }
                }
            }
            Tool::Eraser => {
                let radius = app.eraser_size * 0.5;
                for (x, y) in samples {
                    let (px, py) = app.canvas.last_erase.unwrap_or((x, y));
                    app.canvas.last_erase = Some((x, y));
                    // Sample along the path since the last event, at most half a radius apart.
                    let dist = (x - px).hypot(y - py);
                    let steps = (dist / (radius * 0.5).max(0.5)).ceil().clamp(1.0, 1000.0) as usize;
                    let Some(frame) = app
                        .doc
                        .layers
                        .get(app.active_layer)
                        .and_then(|l| l.frames.get(app.current_frame))
                    else {
                        break;
                    };
                    for i in 0..=steps {
                        let t = i as f32 / steps as f32;
                        let (sx, sy) = (px + (x - px) * t, py + (y - py) * t);
                        for s in &frame.strokes {
                            if s.hit_test(sx, sy, radius) {
                                app.canvas.erasing.insert(s.id);
                            }
                        }
                    }
                }
            }
        }
        ui.ctx().request_repaint();
    }

    // Finish on release (or if the button somehow came up without us seeing it).
    if app.canvas.gesture_active && (released || !down) {
        finish_gesture(app);
    }
}

fn finish_gesture(app: &mut OmniPadApp) {
    app.canvas.gesture_active = false;
    app.canvas.last_erase = None;
    if let Some(points) = app.canvas.live_stroke.take() {
        let c = app.brush_color;
        let stroke = Stroke {
            id: app.doc.next_stroke_id(),
            points,
            color: omni_core::Color::rgba(c.r(), c.g(), c.b(), c.a()),
            width: app.brush_size,
        };
        app.execute(Command::AddStroke {
            layer: app.active_layer,
            frame: app.current_frame,
            stroke,
            index: None,
        });
    }
    if !app.canvas.erasing.is_empty() {
        let mut ids: Vec<_> = app.canvas.erasing.drain().collect();
        ids.sort();
        let commands = ids
            .into_iter()
            .map(|stroke_id| Command::RemoveStroke {
                layer: app.active_layer,
                frame: app.current_frame,
                stroke_id,
            })
            .collect();
        app.execute(Command::Batch {
            label: "Erase".into(),
            commands,
        });
    }
}

// ------------------------------------------------------------------ painting

fn to_color32(c: omni_core::Color) -> Color32 {
    Color32::from_rgba_unmultiplied(c.r, c.g, c.b, c.a)
}

fn paint(app: &OmniPadApp, ui: &egui::Ui, panel: Rect, view: View) {
    let painter = ui.painter_at(panel);
    let doc = &app.doc;
    let paper = Rect::from_min_max(
        view.to_screen(0.0, 0.0),
        view.to_screen(doc.width as f32, doc.height as f32),
    );

    // Drop shadow + paper.
    painter.rect_filled(
        paper.translate(Vec2::splat(4.0)),
        0.0,
        Color32::from_black_alpha(90),
    );
    painter.rect_filled(paper, 0.0, to_color32(doc.background));
    let painter = painter.with_clip_rect(paper.intersect(panel));

    // Onion skin: earlier frames tinted red, later frames tinted blue, fading with distance.
    if app.onion.enabled && !app.playing {
        let n = doc.frame_count();
        let tints = (1..=app.onion.before)
            .filter_map(|d| {
                app.current_frame
                    .checked_sub(d)
                    .map(|f| (f, d, (230, 70, 70)))
            })
            .chain(
                (1..=app.onion.after)
                    .map(|d| (app.current_frame + d, d, (60, 130, 235)))
                    .filter(|(f, _, _)| *f < n),
            );
        for (frame, distance, (r, g, b)) in tints {
            let alpha = app.onion.opacity / distance as f32;
            let tint = Color32::from_rgba_unmultiplied(r, g, b, (alpha * 255.0) as u8);
            for layer in doc.layers.iter().filter(|l| l.visible) {
                for s in &layer.frames[frame].strokes {
                    paint_stroke(&painter, view, s, Some(tint));
                }
            }
        }
    }

    // Current frame, bottom layer first.
    for (li, layer) in doc.layers.iter().enumerate() {
        if !layer.visible {
            continue;
        }
        for s in &layer.frames[app.current_frame].strokes {
            if li == app.active_layer && app.canvas.erasing.contains(&s.id) {
                continue;
            }
            paint_stroke(&painter, view, s, None);
        }
    }

    // The stroke being drawn right now.
    if let Some(points) = &app.canvas.live_stroke {
        let c = app.brush_color;
        let live = Stroke {
            id: StrokeId(0),
            points: points.clone(),
            color: omni_core::Color::rgba(c.r(), c.g(), c.b(), c.a()),
            width: app.brush_size,
        };
        paint_stroke(&painter, view, &live, None);
    }

    // Brush outline under the cursor.
    if let Some(hover) = ui.ctx().pointer_hover_pos().filter(|p| panel.contains(*p)) {
        let size = match app.tool {
            Tool::Brush => app.brush_size,
            Tool::Eraser => app.eraser_size,
        };
        let r = (size * 0.5 * view.zoom).max(1.5);
        let p = ui.painter_at(panel);
        p.circle_stroke(hover, r + 1.0, (1.0, Color32::WHITE));
        p.circle_stroke(hover, r, (1.0, Color32::BLACK));
    }
}

fn paint_stroke(painter: &egui::Painter, view: View, stroke: &Stroke, tint: Option<Color32>) {
    let color = tint.unwrap_or_else(|| to_color32(stroke.color));
    let width = (stroke.width * view.zoom).max(0.5);
    let pts: Vec<Pos2> = stroke
        .points
        .iter()
        .map(|p| view.to_screen(p.x, p.y))
        .collect();
    match pts.as_slice() {
        [] => {}
        [p] => {
            painter.circle_filled(*p, width * 0.5, color);
        }
        [first, .., last] => {
            let (first, last) = (*first, *last);
            painter.line(pts, egui::Stroke::new(width, color));
            // Round caps. (Translucent colours would show darker dots, so skip them there.)
            if color.a() == 255 && width > 2.0 {
                painter.circle_filled(first, width * 0.5, color);
                painter.circle_filled(last, width * 0.5, color);
            }
        }
    }
}
