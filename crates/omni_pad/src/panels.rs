//! Side panels: tools, layers, timeline and the status bar.

use egui::{Color32, RichText, Sense, Vec2};
use omni_core::{BrushSettings, Command, Layer};

use crate::app::{OmniPadApp, Tool};

const SWATCHES: [Color32; 12] = [
    Color32::BLACK,
    Color32::from_gray(90),
    Color32::from_gray(170),
    Color32::WHITE,
    Color32::from_rgb(220, 50, 47),
    Color32::from_rgb(240, 140, 30),
    Color32::from_rgb(245, 210, 50),
    Color32::from_rgb(80, 170, 70),
    Color32::from_rgb(40, 150, 210),
    Color32::from_rgb(60, 70, 190),
    Color32::from_rgb(150, 70, 190),
    Color32::from_rgb(230, 120, 170),
];

/// A named brush preset: its name and a function that produces its settings.
pub type BrushPreset = (&'static str, fn() -> BrushSettings);

/// Built-in brush presets.
pub const BRUSH_PRESETS: [BrushPreset; 4] = [
    ("Ink pen", || BrushSettings {
        size: 8.0,
        hardness: 0.95,
        opacity: 1.0,
        flow: 1.0,
        spacing: 0.08,
        smoothing: 0.45,
        pressure_size: true,
        pressure_opacity: false,
        min_size: 0.1,
    }),
    ("Pencil", || BrushSettings {
        size: 3.0,
        hardness: 0.9,
        opacity: 0.9,
        flow: 1.0,
        spacing: 0.1,
        smoothing: 0.2,
        pressure_size: true,
        pressure_opacity: true,
        min_size: 0.4,
    }),
    ("Marker", || BrushSettings {
        size: 20.0,
        hardness: 0.8,
        opacity: 0.6,
        flow: 1.0,
        spacing: 0.06,
        smoothing: 0.2,
        pressure_size: false,
        pressure_opacity: false,
        min_size: 0.5,
    }),
    ("Soft brush", || BrushSettings {
        size: 60.0,
        hardness: 0.0,
        opacity: 1.0,
        flow: 0.15,
        spacing: 0.06,
        smoothing: 0.1,
        pressure_size: false,
        pressure_opacity: true,
        min_size: 0.5,
    }),
];

pub fn tools(app: &mut OmniPadApp, ui: &mut egui::Ui) {
    egui::ScrollArea::vertical().show(ui, |ui| tools_contents(app, ui));
}

fn tools_contents(app: &mut OmniPadApp, ui: &mut egui::Ui) {
    ui.add_space(6.0);
    ui.heading("Tools");
    ui.horizontal(|ui| {
        ui.selectable_value(&mut app.tool, Tool::Brush, "Brush (B)");
        ui.selectable_value(&mut app.tool, Tool::Eraser, "Eraser (E)");
    });
    ui.separator();

    match app.tool {
        Tool::Brush => {
            ui.label(RichText::new("Presets").strong());
            ui.horizontal_wrapped(|ui| {
                for (name, make) in BRUSH_PRESETS {
                    if ui
                        .selectable_label(app.brush_preset == name, name)
                        .clicked()
                    {
                        app.brush = make();
                        app.brush_preset = name;
                    }
                }
            });
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label("Colour");
                ui.color_edit_button_srgba(&mut app.brush_color);
            });
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::splat(4.0);
                for c in SWATCHES {
                    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(22.0), Sense::click());
                    ui.painter().rect_filled(rect, 3.0, c);
                    if app.brush_color == c {
                        ui.painter().rect_stroke(
                            rect,
                            3.0,
                            (2.0, Color32::WHITE),
                            egui::StrokeKind::Outside,
                        );
                    }
                    if resp.clicked() {
                        app.brush_color = c;
                    }
                }
            });
            ui.label(
                RichText::new("Ctrl+click the canvas to pick a colour")
                    .small()
                    .weak(),
            );
            ui.add_space(6.0);
            brush_settings(ui, &mut app.brush, true);
        }
        Tool::Eraser => {
            brush_settings(ui, &mut app.eraser, false);
        }
    }

    ui.separator();
    ui.heading("Onion skin");
    ui.checkbox(&mut app.onion.enabled, "Show (O)");
    ui.add_enabled_ui(app.onion.enabled, |ui| {
        ui.horizontal(|ui| {
            ui.label("Before");
            ui.add(egui::DragValue::new(&mut app.onion.before).range(0..=5));
            ui.label("After");
            ui.add(egui::DragValue::new(&mut app.onion.after).range(0..=5));
        });
        ui.label("Strength");
        ui.add(egui::Slider::new(&mut app.onion.opacity, 0.05..=1.0));
    });
}

/// Sliders for one brush's settings.
fn brush_settings(ui: &mut egui::Ui, b: &mut BrushSettings, show_flow: bool) {
    let slider_width = ui.available_width() - 60.0;
    ui.spacing_mut().slider_width = slider_width.max(80.0);
    ui.label("Size  [ ]");
    ui.add(egui::Slider::new(&mut b.size, 1.0..=500.0).logarithmic(true));
    ui.label("Opacity");
    ui.add(egui::Slider::new(&mut b.opacity, 0.01..=1.0));
    ui.label("Hardness");
    ui.add(egui::Slider::new(&mut b.hardness, 0.0..=1.0));
    if show_flow {
        ui.label("Flow");
        ui.add(egui::Slider::new(&mut b.flow, 0.01..=1.0));
    }
    ui.label("Smoothing");
    ui.add(egui::Slider::new(&mut b.smoothing, 0.0..=0.95));
    ui.add_space(4.0);
    ui.label(RichText::new("Pen pressure").strong());
    ui.checkbox(&mut b.pressure_size, "Changes size");
    ui.checkbox(&mut b.pressure_opacity, "Changes opacity");
    egui::CollapsingHeader::new("Advanced").show(ui, |ui| {
        ui.label("Dab spacing");
        ui.add(egui::Slider::new(&mut b.spacing, 0.02..=1.0).logarithmic(true));
        ui.add_enabled_ui(b.pressure_size, |ui| {
            ui.label("Smallest size (light pressure)");
            ui.add(egui::Slider::new(&mut b.min_size, 0.0..=1.0));
        });
    });
}

pub fn layers(app: &mut OmniPadApp, ui: &mut egui::Ui) {
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        ui.heading("Layers");
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let can_delete = app.doc.layers.len() > 1;
            if ui
                .add_enabled(can_delete, egui::Button::new("Delete"))
                .on_hover_text("Delete the selected layer")
                .clicked()
            {
                app.execute(Command::DeleteLayer {
                    at: app.active_layer,
                });
            }
            if ui
                .button("+ New")
                .on_hover_text("Add a layer above the selected one")
                .clicked()
            {
                let name = format!("Layer {}", app.doc.layers.len() + 1);
                let at = app.active_layer + 1;
                app.execute(Command::AddLayer {
                    at,
                    layer: Layer::new(name, 0),
                });
                app.active_layer = at.min(app.doc.layers.len() - 1);
            }
        });
    });
    ui.separator();

    let mut commands = Vec::new();
    egui::ScrollArea::vertical().show(ui, |ui| {
        // Top of the list = top of the stack.
        for i in (0..app.doc.layers.len()).rev() {
            let layer = &app.doc.layers[i];
            ui.horizontal(|ui| {
                let mut visible = layer.visible;
                if ui
                    .checkbox(&mut visible, "")
                    .on_hover_text("Show / hide")
                    .changed()
                {
                    commands.push(Command::SetLayerVisible { layer: i, visible });
                }

                let editing = matches!(&app.renaming_layer, Some((idx, _)) if *idx == i);
                if editing {
                    let (_, text) = app.renaming_layer.as_mut().unwrap();
                    let mut output = egui::TextEdit::singleline(text)
                        .desired_width(130.0)
                        .show(ui);
                    let resp = output.response.clone();
                    // Grab focus once when renaming starts, with the old name selected so
                    // typing replaces it. (Grabbing focus every frame was the bug that
                    // stopped Enter from confirming the new name.)
                    if app.rename_needs_focus {
                        resp.request_focus();
                        let all = egui::text::CCursorRange::select_all_str(text);
                        output.state.cursor.set_char_range(Some(all));
                        output.state.store(ui.ctx(), resp.id);
                        app.rename_needs_focus = false;
                    }
                    let (enter, escape) = ui.input(|i| {
                        (
                            i.key_pressed(egui::Key::Enter),
                            i.key_pressed(egui::Key::Escape),
                        )
                    });
                    if escape {
                        app.renaming_layer = None; // cancel, keep the old name
                    } else if enter || resp.lost_focus() {
                        let (_, name) = app.renaming_layer.take().unwrap();
                        let name = name.trim().to_string();
                        if !name.is_empty() && name != app.doc.layers[i].name {
                            commands.push(Command::RenameLayer { layer: i, name });
                        }
                    }
                } else {
                    let resp = ui
                        .selectable_label(app.active_layer == i, &layer.name)
                        .on_hover_text("Double-click to rename");
                    if resp.clicked() {
                        app.active_layer = i;
                    }
                    if resp.double_clicked() {
                        app.renaming_layer = Some((i, layer.name.clone()));
                        app.rename_needs_focus = true;
                    }
                }
            });
        }
    });
    for c in commands {
        app.execute(c);
    }
}

pub fn status_bar(app: &mut OmniPadApp, ui: &mut egui::Ui) {
    ui.horizontal_centered(|ui| {
        ui.label(&app.status);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(format!("{:.0}%", app.canvas.zoom() * 100.0));
            ui.separator();
            ui.label(format!("{} × {}", app.doc.width, app.doc.height));
            if let Some((done, total)) = app.export_progress() {
                ui.separator();
                ui.add(
                    egui::ProgressBar::new(done as f32 / total.max(1) as f32)
                        .desired_width(160.0)
                        .text(format!("Exporting {done}/{total}")),
                );
            }
        });
    });
}
