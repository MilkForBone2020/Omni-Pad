//! The timeline panel: transport buttons, frame ruler with playhead, thumbnails and a
//! grid with one row per layer and one cell per frame.
//!
//! ```text
//! [|<] [<] [>] [>|] [>>|] [loop] | [+] [dup] [del] | FPS 12   Frame 3/24   [onion] width
//! ┌──────────────┬───┬───┬───┬───┬───┬────
//! │              │ 1 │ 2 │ 3▼│ 4 │ 5 │       <- ruler: click/drag to scrub
//! │              │img│img│img│img│img│       <- thumbnails
//! │ 👁 Layer 2   │ ■ │   │ ■ │   │   │       <- filled cell = this layer has drawing there
//! │ 👁 Layer 1   │ ■ │ ■ │ ■ │ ■ │ ■ │
//! └──────────────┴───┴───┴───┴───┴───┴────
//! ```
//!
//! The grid is painted by hand (rather than built from widgets) so it stays fast with
//! hundreds of frames and can scroll horizontally while the layer names stay put.

use std::collections::HashMap;

use egui::{
    Align2, Color32, ColorImage, FontId, Pos2, Rect, Response, Sense, Shape, Stroke, TextureHandle,
    Vec2,
};
use omni_core::Command;

use crate::app::OmniPadApp;

const NAMES_WIDTH: f32 = 150.0;
const RULER_HEIGHT: f32 = 22.0;
const ROW_HEIGHT: f32 = 26.0;
/// Size of the thumbnail images (drawn scaled to fit the cell).
const THUMB_W: u32 = 96;
const THUMB_H: u32 = 54;
/// Thumbnails are only shown when frame columns are at least this wide.
const MIN_THUMB_COLUMN: f32 = 40.0;

const PLAYHEAD: Color32 = Color32::from_rgb(240, 130, 40);
const GRID_BG: Color32 = Color32::from_gray(38);
const GRID_LINE: Color32 = Color32::from_gray(52);

/// One colour per layer (cycled), used for its filled cells.
const LAYER_COLORS: [Color32; 6] = [
    Color32::from_rgb(90, 140, 220),
    Color32::from_rgb(100, 180, 110),
    Color32::from_rgb(220, 160, 70),
    Color32::from_rgb(190, 100, 190),
    Color32::from_rgb(80, 180, 190),
    Color32::from_rgb(210, 100, 100),
];

pub struct TimelineState {
    /// Horizontal scroll in pixels.
    scroll_x: f32,
    /// Vertical scroll of the layer rows in pixels.
    scroll_y: f32,
    /// Width of one frame column in pixels.
    pub column_width: f32,
    pub show_thumbnails: bool,
    /// The user is dragging in the ruler.
    scrubbing: bool,
    /// Frame shown last repaint, to auto-scroll when it changes.
    last_frame: usize,
    thumbnails: HashMap<usize, Thumbnail>,
}

struct Thumbnail {
    /// Identifies the frame contents the thumbnail was made from.
    key: u64,
    texture: TextureHandle,
}

impl Default for TimelineState {
    fn default() -> Self {
        TimelineState {
            scroll_x: 0.0,
            scroll_y: 0.0,
            column_width: 64.0,
            show_thumbnails: true,
            scrubbing: false,
            last_frame: usize::MAX,
            thumbnails: HashMap::new(),
        }
    }
}

pub fn show(app: &mut OmniPadApp, ui: &mut egui::Ui) {
    ui.add_space(4.0);
    toolbar(app, ui);
    ui.add_space(4.0);
    let area = ui.available_rect_before_wrap();
    let response = ui.allocate_rect(area, Sense::click_and_drag());
    grid(app, ui, area, &response);
}

// ------------------------------------------------------------------ toolbar

#[derive(Clone, Copy)]
enum Icon {
    First,
    Prev,
    Play,
    Pause,
    Next,
    Last,
    Loop,
    Add,
    Duplicate,
    Delete,
    Onion,
}

/// A small square button with a hand-drawn icon.
fn icon_button(ui: &mut egui::Ui, icon: Icon, tip: &str, enabled: bool, on: bool) -> Response {
    // Disabled buttons only sense hover, so they can show a tooltip but never click.
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(28.0, 24.0), sense);
    let resp = resp.on_hover_text(tip);
    let hovered = enabled && resp.hovered();
    let bg = if on {
        Color32::from_rgb(55, 95, 160)
    } else if hovered {
        Color32::from_gray(70)
    } else {
        Color32::from_gray(50)
    };
    let p = ui.painter();
    p.rect_filled(rect, 4.0, bg);
    let fg = if enabled {
        Color32::from_gray(230)
    } else {
        Color32::from_gray(100)
    };
    draw_icon(p, rect.shrink(6.0), icon, fg);
    resp
}

fn triangle(p: &egui::Painter, r: Rect, pointing_right: bool, color: Color32) {
    let pts = if pointing_right {
        vec![r.left_top(), r.right_center(), r.left_bottom()]
    } else {
        vec![r.right_top(), r.left_center(), r.right_bottom()]
    };
    p.add(Shape::convex_polygon(pts, color, Stroke::NONE));
}

fn bar(p: &egui::Painter, r: Rect, x: f32, color: Color32) {
    p.rect_filled(
        Rect::from_min_max(Pos2::new(x, r.top()), Pos2::new(x + 2.5, r.bottom())),
        0.0,
        color,
    );
}

fn draw_icon(p: &egui::Painter, r: Rect, icon: Icon, c: Color32) {
    let line = Stroke::new(1.8, c);
    match icon {
        Icon::Play => triangle(p, r.shrink2(Vec2::new(1.5, 0.0)), true, c),
        Icon::Pause => {
            bar(p, r, r.left() + 2.0, c);
            bar(p, r, r.right() - 4.5, c);
        }
        Icon::Prev => {
            bar(p, r, r.left() + 1.0, c);
            triangle(
                p,
                Rect::from_min_max(Pos2::new(r.left() + 4.0, r.top()), r.max),
                false,
                c,
            );
        }
        Icon::Next => {
            triangle(
                p,
                Rect::from_min_max(r.min, Pos2::new(r.right() - 4.0, r.bottom())),
                true,
                c,
            );
            bar(p, r, r.right() - 3.5, c);
        }
        Icon::First => {
            bar(p, r, r.left(), c);
            let half = r.width() * 0.5;
            let a = Rect::from_min_max(Pos2::new(r.left() + 3.0, r.top()), r.max);
            triangle(p, a.with_max_x(a.left() + half), false, c);
            triangle(p, a.with_min_x(a.left() + half - 1.0), false, c);
        }
        Icon::Last => {
            bar(p, r, r.right() - 2.5, c);
            let half = r.width() * 0.5;
            let a = Rect::from_min_max(r.min, Pos2::new(r.right() - 3.0, r.bottom()));
            triangle(p, a.with_max_x(a.left() + half + 1.0), true, c);
            triangle(p, a.with_min_x(a.left() + half), true, c);
        }
        Icon::Loop => {
            // Three quarters of a circle with an arrow head.
            let center = r.center();
            let radius = r.width().min(r.height()) * 0.45;
            let pts: Vec<Pos2> = (0..=20)
                .map(|i| {
                    let a = std::f32::consts::PI * (0.25 + 1.5 * i as f32 / 20.0);
                    center + radius * Vec2::new(a.cos(), -a.sin())
                })
                .collect();
            let end = *pts.last().unwrap();
            p.add(Shape::line(pts, line));
            p.add(Shape::convex_polygon(
                vec![
                    end + Vec2::new(-3.5, -2.5),
                    end + Vec2::new(3.5, -2.5),
                    end + Vec2::new(0.0, 3.0),
                ],
                c,
                Stroke::NONE,
            ));
        }
        Icon::Add => {
            p.line_segment([r.center_top(), r.center_bottom()], line);
            p.line_segment([r.left_center(), r.right_center()], line);
        }
        Icon::Duplicate => {
            let s = r.width() * 0.62;
            let back = Rect::from_min_size(r.min, Vec2::splat(s));
            let front = Rect::from_min_size(r.max - Vec2::splat(s), Vec2::splat(s));
            p.rect_stroke(back, 1.5, line, egui::StrokeKind::Inside);
            p.rect_filled(front, 1.5, Color32::from_gray(50));
            p.rect_stroke(front, 1.5, line, egui::StrokeKind::Inside);
        }
        Icon::Delete => {
            // A bin: lid, handle and body.
            let lid_y = r.top() + 2.5;
            p.line_segment(
                [Pos2::new(r.left(), lid_y), Pos2::new(r.right(), lid_y)],
                line,
            );
            p.line_segment(
                [
                    Pos2::new(r.center().x - 2.0, r.top()),
                    Pos2::new(r.center().x + 2.0, r.top()),
                ],
                line,
            );
            let body = Rect::from_min_max(
                Pos2::new(r.left() + 2.0, lid_y + 2.0),
                Pos2::new(r.right() - 2.0, r.bottom()),
            );
            p.rect_stroke(body, 1.5, line, egui::StrokeKind::Inside);
        }
        Icon::Onion => {
            let rad = r.height() * 0.38;
            p.circle_stroke(r.center() - Vec2::new(3.0, 0.0), rad, line);
            p.circle_stroke(r.center() + Vec2::new(3.0, 0.0), rad, line);
        }
    }
}

fn toolbar(app: &mut OmniPadApp, ui: &mut egui::Ui) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 3.0;
        let last = app.doc.frame_count() - 1;

        if icon_button(ui, Icon::First, "First frame", true, false).clicked() {
            app.playing = false;
            app.set_frame(0);
        }
        if icon_button(ui, Icon::Prev, "Previous frame  (←)", true, false).clicked() {
            app.playing = false;
            app.step_frame(-1);
        }
        let (icon, tip) = if app.playing {
            (Icon::Pause, "Pause  (Space)")
        } else {
            (Icon::Play, "Play  (Space)")
        };
        if icon_button(ui, icon, tip, true, app.playing).clicked() {
            app.toggle_play();
        }
        if icon_button(ui, Icon::Next, "Next frame  (→)", true, false).clicked() {
            app.playing = false;
            app.step_frame(1);
        }
        if icon_button(ui, Icon::Last, "Last frame", true, false).clicked() {
            app.playing = false;
            app.set_frame(last);
        }
        if icon_button(ui, Icon::Loop, "Loop playback", true, app.looping).clicked() {
            app.looping = !app.looping;
        }

        ui.add_space(6.0);
        ui.separator();
        ui.add_space(6.0);

        if icon_button(
            ui,
            Icon::Add,
            "Insert a blank frame after this one",
            true,
            false,
        )
        .clicked()
        {
            let at = app.current_frame + 1;
            app.execute(Command::InsertFrame { at, cels: vec![] });
            app.set_frame(at);
        }
        if icon_button(ui, Icon::Duplicate, "Duplicate this frame", true, false).clicked() {
            let at = app.current_frame + 1;
            // Tiles are shared copy-on-write, so this copy is cheap.
            let cels = app
                .doc
                .layers
                .iter()
                .map(|l| l.frames[app.current_frame].clone())
                .collect();
            app.execute(Command::InsertFrame { at, cels });
            app.set_frame(at);
        }
        let can_delete = app.doc.frame_count() > 1;
        if icon_button(ui, Icon::Delete, "Delete this frame", can_delete, false).clicked() {
            app.execute(Command::DeleteFrame {
                at: app.current_frame,
            });
        }

        ui.add_space(6.0);
        ui.separator();
        ui.add_space(6.0);

        if icon_button(ui, Icon::Onion, "Onion skin  (O)", true, app.onion.enabled).clicked() {
            app.onion.enabled = !app.onion.enabled;
        }
        ui.add_space(8.0);
        let mut fps = app.doc.fps;
        ui.label("FPS");
        ui.add(egui::DragValue::new(&mut fps).range(1..=60).speed(0.1));
        if fps != app.doc.fps {
            app.execute(Command::SetFps { fps });
        }
        ui.add_space(8.0);
        ui.label(
            egui::RichText::new(format!(
                "Frame {} / {}",
                app.current_frame + 1,
                app.doc.frame_count()
            ))
            .monospace(),
        );

        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.add(
                egui::Slider::new(&mut app.timeline.column_width, 20.0..=120.0).show_value(false),
            )
            .on_hover_text("Frame width  (Ctrl+scroll over the timeline)");
            ui.label("Zoom");
            ui.checkbox(&mut app.timeline.show_thumbnails, "Thumbnails");
        });
    });
}

// ------------------------------------------------------------------ grid

fn grid(app: &mut OmniPadApp, ui: &egui::Ui, area: Rect, response: &Response) {
    let n = app.doc.frame_count();
    let layers = app.doc.layers.len();
    let tl = &mut app.timeline;
    let cw = tl.column_width;
    let thumbs = tl.show_thumbnails && cw >= MIN_THUMB_COLUMN;
    let thumb_h = if thumbs {
        (cw - 6.0) * THUMB_H as f32 / THUMB_W as f32 + 8.0
    } else {
        0.0
    };

    // Regions.
    let grid_left = area.left() + NAMES_WIDTH;
    let ruler = Rect::from_min_max(
        Pos2::new(grid_left, area.top()),
        Pos2::new(area.right(), area.top() + RULER_HEIGHT),
    );
    let thumb_row = Rect::from_min_max(
        Pos2::new(grid_left, ruler.bottom()),
        Pos2::new(area.right(), ruler.bottom() + thumb_h),
    );
    let rows_top = thumb_row.bottom();
    let rows = Rect::from_min_max(Pos2::new(grid_left, rows_top), area.right_bottom());
    let names = Rect::from_min_max(
        Pos2::new(area.left(), rows_top),
        Pos2::new(grid_left, area.bottom()),
    );

    // ---- scrolling & zoom
    let content_w = n as f32 * cw;
    let content_h = layers as f32 * ROW_HEIGHT;
    if response.hovered() {
        let (delta, ctrl, shift) = ui.input(|i| {
            (
                i.smooth_scroll_delta,
                i.modifiers.command,
                i.modifiers.shift,
            )
        });
        if ctrl && delta.y != 0.0 {
            // Zoom columns around the pointer.
            let pointer_x = ui
                .input(|i| i.pointer.hover_pos())
                .map_or(grid_left, |p| p.x);
            let frame_at = (pointer_x - grid_left + tl.scroll_x) / cw;
            tl.column_width = (cw * (delta.y / 200.0).exp()).clamp(20.0, 120.0);
            tl.scroll_x = frame_at * tl.column_width - (pointer_x - grid_left);
        } else if shift || delta.x.abs() > delta.y.abs() || content_h <= rows.height() {
            tl.scroll_x -= if delta.x != 0.0 { delta.x } else { delta.y };
        } else {
            tl.scroll_y -= delta.y;
        }
    }
    let cw = tl.column_width;
    let content_w = content_w.max(n as f32 * cw);

    // Keep the current frame in view when it changes (stepping, playback, new frames).
    if tl.last_frame != app.current_frame {
        let x0 = app.current_frame as f32 * cw;
        let view_w = ruler.width();
        if x0 < tl.scroll_x {
            tl.scroll_x = x0;
        } else if x0 + cw > tl.scroll_x + view_w {
            tl.scroll_x = x0 + cw - view_w;
        }
        tl.last_frame = app.current_frame;
    }
    tl.scroll_x = tl
        .scroll_x
        .clamp(0.0, (content_w - ruler.width() + cw).max(0.0));
    tl.scroll_y = tl.scroll_y.clamp(0.0, (content_h - rows.height()).max(0.0));
    let (sx, sy) = (tl.scroll_x, tl.scroll_y);

    let col_x = |f: usize| grid_left + f as f32 * cw - sx;
    let frame_at = |x: f32| (((x - grid_left + sx) / cw).floor().max(0.0) as usize).min(n - 1);
    // Display order: top layer first.
    let row_y = |row: usize| rows_top + row as f32 * ROW_HEIGHT - sy;
    let layer_of_row = |row: usize| layers - 1 - row;

    // ---- input
    let (pressed, down, pointer) = ui.input(|i| {
        (
            i.pointer.primary_pressed(),
            i.pointer.primary_down(),
            i.pointer.interact_pos(),
        )
    });
    if let Some(p) = pointer {
        if pressed && response.contains_pointer() {
            if ruler.contains(p) || thumb_row.contains(p) {
                tl.scrubbing = true;
            } else if rows.contains(p) {
                let row = ((p.y - rows_top + sy) / ROW_HEIGHT).floor();
                if row >= 0.0 && (row as usize) < layers {
                    app.active_layer = layer_of_row(row as usize);
                }
                app.playing = false;
                app.current_frame = frame_at(p.x);
            } else if names.contains(p) {
                let row = ((p.y - rows_top + sy) / ROW_HEIGHT).floor();
                if row >= 0.0 && (row as usize) < layers {
                    let li = layer_of_row(row as usize);
                    if p.x < names.left() + 26.0 {
                        let visible = !app.doc.layers[li].visible;
                        app.execute(Command::SetLayerVisible { layer: li, visible });
                    } else {
                        app.active_layer = li;
                    }
                }
            }
        }
        if app.timeline.scrubbing {
            if down {
                app.playing = false;
                app.current_frame = frame_at(p.x);
            } else {
                app.timeline.scrubbing = false;
            }
        }
    }
    if !down {
        app.timeline.scrubbing = false;
    }

    // ---- painting
    let painter = ui.painter_at(area);
    painter.rect_filled(area, 0.0, GRID_BG);

    let first_visible = (sx / cw).floor().max(0.0) as usize;
    let last_visible = (((sx + ruler.width()) / cw).ceil() as usize).min(n.saturating_sub(1));
    let current = app.current_frame;

    // Ruler.
    {
        let p = painter.with_clip_rect(ruler);
        p.rect_filled(ruler, 0.0, Color32::from_gray(30));
        let label_every = if cw >= 28.0 { 1 } else { 5 };
        for f in first_visible..=last_visible {
            let x = col_x(f);
            let major = (f + 1) % 5 == 0 || f == 0;
            let tick_h = if major { 8.0 } else { 4.0 };
            p.line_segment(
                [
                    Pos2::new(x, ruler.bottom() - tick_h),
                    Pos2::new(x, ruler.bottom()),
                ],
                Stroke::new(1.0, Color32::from_gray(80)),
            );
            if (f + 1) % label_every == 0 || f == 0 {
                let color = if f == current {
                    Color32::WHITE
                } else {
                    Color32::from_gray(160)
                };
                p.text(
                    Pos2::new(x + cw * 0.5, ruler.center().y - 2.0),
                    Align2::CENTER_CENTER,
                    (f + 1).to_string(),
                    FontId::monospace(10.0),
                    color,
                );
            }
        }
    }

    // Thumbnails.
    if thumbs {
        let ctx = ui.ctx().clone();
        let p = painter.with_clip_rect(thumb_row);
        let mut budget = 3; // build at most a few per repaint so nothing stutters
        for f in first_visible..=last_visible {
            let cell = Rect::from_min_size(
                Pos2::new(col_x(f) + 3.0, thumb_row.top() + 4.0),
                Vec2::new(cw - 6.0, thumb_h - 8.0),
            );
            match thumbnail(app, &ctx, f, &mut budget) {
                Some(id) => {
                    p.image(
                        id,
                        cell,
                        Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                        Color32::WHITE,
                    );
                }
                None => {
                    p.rect_filled(cell, 2.0, Color32::from_gray(60));
                    ui.ctx().request_repaint();
                }
            }
            let outline = if f == current {
                Stroke::new(2.0, PLAYHEAD)
            } else {
                Stroke::new(1.0, Color32::from_gray(25))
            };
            p.rect_stroke(cell, 2.0, outline, egui::StrokeKind::Outside);
        }
    }

    // Layer rows.
    {
        let p = painter.with_clip_rect(rows);
        // Current-frame column highlight.
        p.rect_filled(
            Rect::from_min_max(
                Pos2::new(col_x(current), rows.top()),
                Pos2::new(col_x(current) + cw, rows.bottom()),
            ),
            0.0,
            Color32::from_rgba_unmultiplied(240, 130, 40, 25),
        );
        for row in 0..layers {
            let li = layer_of_row(row);
            let y = row_y(row);
            let row_rect = Rect::from_min_max(
                Pos2::new(rows.left(), y),
                Pos2::new(rows.right(), y + ROW_HEIGHT),
            );
            if li == app.active_layer {
                p.rect_filled(
                    row_rect,
                    0.0,
                    Color32::from_rgba_unmultiplied(80, 120, 200, 30),
                );
            }
            let layer = &app.doc.layers[li];
            let color = LAYER_COLORS[li % LAYER_COLORS.len()];
            for f in first_visible..=last_visible {
                let cell = Rect::from_min_size(
                    Pos2::new(col_x(f) + 2.0, y + 4.0),
                    Vec2::new(cw - 4.0, ROW_HEIGHT - 8.0),
                );
                if !layer.frames[f].is_empty() {
                    let c = if layer.visible {
                        color
                    } else {
                        color.gamma_multiply(0.35)
                    };
                    p.rect_filled(cell, 3.0, c);
                } else {
                    p.rect_stroke(
                        cell,
                        3.0,
                        Stroke::new(1.0, GRID_LINE),
                        egui::StrokeKind::Inside,
                    );
                }
            }
            p.line_segment(
                [
                    Pos2::new(rows.left(), y + ROW_HEIGHT),
                    Pos2::new(rows.right(), y + ROW_HEIGHT),
                ],
                Stroke::new(1.0, GRID_LINE),
            );
        }
        // End of timeline marker.
        let end_x = col_x(n);
        p.line_segment(
            [
                Pos2::new(end_x, rows.top()),
                Pos2::new(end_x, rows.bottom()),
            ],
            Stroke::new(1.0, Color32::from_gray(90)),
        );
    }

    // Layer names column.
    {
        let header = Rect::from_min_max(area.min, Pos2::new(grid_left, rows_top));
        painter.rect_filled(header, 0.0, Color32::from_gray(30));
        painter.text(
            Pos2::new(header.left() + 10.0, header.top() + RULER_HEIGHT * 0.5),
            Align2::LEFT_CENTER,
            "Layers",
            FontId::proportional(12.0),
            Color32::from_gray(150),
        );
        let p = painter.with_clip_rect(names);
        p.rect_filled(names, 0.0, Color32::from_gray(32));
        for row in 0..layers {
            let li = layer_of_row(row);
            let y = row_y(row);
            let layer = &app.doc.layers[li];
            let row_rect = Rect::from_min_max(
                Pos2::new(names.left(), y),
                Pos2::new(names.right(), y + ROW_HEIGHT),
            );
            if li == app.active_layer {
                p.rect_filled(row_rect, 0.0, Color32::from_rgb(50, 80, 130));
            }
            // Colour tag.
            p.rect_filled(
                Rect::from_min_size(row_rect.min, Vec2::new(3.0, ROW_HEIGHT)),
                0.0,
                LAYER_COLORS[li % LAYER_COLORS.len()],
            );
            draw_eye(
                &p,
                Pos2::new(names.left() + 15.0, y + ROW_HEIGHT * 0.5),
                layer.visible,
            );
            p.text(
                Pos2::new(names.left() + 30.0, y + ROW_HEIGHT * 0.5),
                Align2::LEFT_CENTER,
                &layer.name,
                FontId::proportional(13.0),
                if layer.visible {
                    Color32::from_gray(225)
                } else {
                    Color32::from_gray(120)
                },
            );
            p.line_segment(
                [
                    Pos2::new(names.left(), y + ROW_HEIGHT),
                    Pos2::new(names.right(), y + ROW_HEIGHT),
                ],
                Stroke::new(1.0, GRID_LINE),
            );
        }
        painter.line_segment(
            [
                Pos2::new(grid_left, area.top()),
                Pos2::new(grid_left, area.bottom()),
            ],
            Stroke::new(1.0, Color32::from_gray(60)),
        );
    }

    // Playhead: line through everything plus a handle in the ruler.
    let px = col_x(current) + cw * 0.5;
    if px >= grid_left && px <= area.right() {
        let p = painter.with_clip_rect(Rect::from_min_max(
            Pos2::new(grid_left, area.top()),
            area.max,
        ));
        // The line starts below the thumbnails so it doesn't cover them.
        p.line_segment(
            [Pos2::new(px, rows_top), Pos2::new(px, area.bottom())],
            Stroke::new(1.5, PLAYHEAD),
        );
        let handle = Rect::from_center_size(
            Pos2::new(px, ruler.top() + 8.0),
            Vec2::new(cw.min(30.0) - 4.0, 14.0),
        );
        p.rect_filled(handle, 3.0, PLAYHEAD);
        p.text(
            handle.center(),
            Align2::CENTER_CENTER,
            (current + 1).to_string(),
            FontId::monospace(10.0),
            Color32::BLACK,
        );
        p.add(Shape::convex_polygon(
            vec![
                Pos2::new(px - 4.0, handle.bottom()),
                Pos2::new(px + 4.0, handle.bottom()),
                Pos2::new(px, handle.bottom() + 5.0),
            ],
            PLAYHEAD,
            Stroke::NONE,
        ));
    }
}

fn draw_eye(p: &egui::Painter, c: Pos2, open: bool) {
    let color = if open {
        Color32::from_gray(210)
    } else {
        Color32::from_gray(90)
    };
    let stroke = Stroke::new(1.3, color);
    // Almond outline from two arcs.
    let (w, h) = (7.0, 4.0);
    let arc = |sign: f32| -> Vec<Pos2> {
        (0..=10)
            .map(|i| {
                let t = i as f32 / 10.0;
                let x = -w + 2.0 * w * t;
                let y = sign * h * (1.0 - (x / w).powi(2));
                c + Vec2::new(x, y)
            })
            .collect()
    };
    p.add(Shape::line(arc(1.0), stroke));
    p.add(Shape::line(arc(-1.0), stroke));
    if open {
        p.circle_filled(c, 2.2, color);
    } else {
        p.line_segment([c + Vec2::new(-6.0, 5.0), c + Vec2::new(6.0, -5.0)], stroke);
    }
}

/// The thumbnail texture for a frame, building it if needed (within `budget`).
fn thumbnail(
    app: &mut OmniPadApp,
    ctx: &egui::Context,
    frame: usize,
    budget: &mut u32,
) -> Option<egui::TextureId> {
    let key = thumbnail_key(&app.doc, frame);
    if let Some(t) = app.timeline.thumbnails.get(&frame)
        && t.key == key
    {
        return Some(t.texture.id());
    }
    if *budget == 0 {
        // Show the old thumbnail (if any) until there's time to rebuild it.
        return app.timeline.thumbnails.get(&frame).map(|t| t.texture.id());
    }
    *budget -= 1;
    let px = omni_export::render_thumbnail(&app.doc, frame, THUMB_W, THUMB_H);
    let image = ColorImage::from_rgba_premultiplied([THUMB_W as usize, THUMB_H as usize], &px);
    match app.timeline.thumbnails.get_mut(&frame) {
        Some(t) => {
            t.texture.set(image, egui::TextureOptions::LINEAR);
            t.key = key;
        }
        None => {
            let texture =
                ctx.load_texture(format!("thumb{frame}"), image, egui::TextureOptions::LINEAR);
            app.timeline
                .thumbnails
                .insert(frame, Thumbnail { key, texture });
        }
    }
    // Forget thumbnails of frames that no longer exist.
    let n = app.doc.frame_count();
    app.timeline.thumbnails.retain(|f, _| *f < n);
    app.timeline.thumbnails.get(&frame).map(|t| t.texture.id())
}

/// A number that changes whenever anything visible in a frame's thumbnail changes.
fn thumbnail_key(doc: &omni_core::Document, frame: usize) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    let bg = doc.background;
    (bg.r, bg.g, bg.b, doc.width, doc.height).hash(&mut h);
    for layer in &doc.layers {
        layer.visible.hash(&mut h);
        layer.frames[frame].image.generation().hash(&mut h);
    }
    h.finish()
}
