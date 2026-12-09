//! Application state, menus, shortcuts and file handling.

use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};

use egui::{Key, KeyboardShortcut, Modifiers};
use omni_core::{BrushSettings, Command, Document, History, io as doc_io};

use crate::canvas::{self, CanvasState};
use crate::panels;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Brush,
    Eraser,
}

pub struct OnionSkin {
    pub enabled: bool,
    pub before: usize,
    pub after: usize,
    pub opacity: f32,
}

/// Something the user asked for that has to wait for "Save changes?" to be answered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pending {
    New,
    Open,
    Quit,
}

enum ExportMsg {
    Progress(usize, usize),
    Done(Result<String, String>),
}

struct ExportJob {
    rx: Receiver<ExportMsg>,
    progress: (usize, usize),
}

pub struct OmniPadApp {
    pub doc: Document,
    pub history: History,
    pub path: Option<PathBuf>,
    saved_state: u64,

    pub current_frame: usize,
    pub active_layer: usize,

    pub tool: Tool,
    pub brush_color: egui::Color32,
    pub brush: BrushSettings,
    pub eraser: BrushSettings,
    /// Name of the brush preset last picked (shown highlighted in the panel).
    pub brush_preset: &'static str,
    pub onion: OnionSkin,

    pub playing: bool,
    pub looping: bool,
    play_clock: f64,

    pub canvas: CanvasState,
    pub renaming_layer: Option<(usize, String)>,
    /// Set when renaming starts, so the text box grabs keyboard focus once.
    pub rename_needs_focus: bool,
    pub timeline: crate::timeline::TimelineState,

    pending: Option<Pending>,
    allow_close: bool,
    export: Option<ExportJob>,
    pub status: String,
    last_title: String,
}

impl OmniPadApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        cc.egui_ctx.set_visuals(egui::Visuals::dark());
        let history = History::default();
        OmniPadApp {
            doc: Document::default(),
            saved_state: history.state_id(),
            history,
            path: None,
            current_frame: 0,
            active_layer: 0,
            tool: Tool::Brush,
            brush_color: egui::Color32::BLACK,
            brush: (crate::panels::BRUSH_PRESETS[0].1)(),
            eraser: BrushSettings {
                size: 30.0,
                hardness: 0.6,
                smoothing: 0.2,
                pressure_size: true,
                ..Default::default()
            },
            brush_preset: crate::panels::BRUSH_PRESETS[0].0,
            onion: OnionSkin {
                enabled: true,
                before: 1,
                after: 1,
                opacity: 0.35,
            },
            playing: false,
            looping: true,
            play_clock: 0.0,
            canvas: CanvasState::default(),
            renaming_layer: None,
            rename_needs_focus: false,
            timeline: crate::timeline::TimelineState::default(),
            pending: None,
            allow_close: false,
            export: None,
            status: "Welcome to Omni-Pad".into(),
            last_title: String::new(),
        }
    }

    pub fn is_dirty(&self) -> bool {
        self.history.state_id() != self.saved_state
    }

    /// Run a command through the undo history. All document edits come through here.
    /// Returns false (and shows why in the status bar) if the command was refused.
    pub fn execute(&mut self, command: Command) -> bool {
        let ok = match self.history.execute(&mut self.doc, command) {
            Ok(()) => true,
            Err(e) => {
                self.status = format!("Couldn't do that: {e}");
                false
            }
        };
        self.clamp_selection();
        ok
    }

    pub fn undo(&mut self) {
        self.status = match self.history.undo(&mut self.doc) {
            Some(label) => format!("Undid {label}"),
            None => "Nothing to undo".into(),
        };
        self.clamp_selection();
    }

    pub fn redo(&mut self) {
        self.status = match self.history.redo(&mut self.doc) {
            Some(label) => format!("Redid {label}"),
            None => "Nothing to redo".into(),
        };
        self.clamp_selection();
    }

    fn clamp_selection(&mut self) {
        self.current_frame = self
            .current_frame
            .min(self.doc.frame_count().saturating_sub(1));
        self.active_layer = self
            .active_layer
            .min(self.doc.layers.len().saturating_sub(1));
    }

    pub fn set_frame(&mut self, frame: usize) {
        self.current_frame = frame.min(self.doc.frame_count().saturating_sub(1));
    }

    pub fn step_frame(&mut self, delta: isize) {
        let n = self.doc.frame_count() as isize;
        let f = (self.current_frame as isize + delta).rem_euclid(n);
        self.current_frame = f as usize;
    }

    pub fn toggle_play(&mut self) {
        self.playing = !self.playing;
        self.play_clock = 0.0;
    }

    // ---------------------------------------------------------------- files

    fn replace_document(&mut self, doc: Document, path: Option<PathBuf>) {
        self.doc = doc;
        self.path = path;
        self.history.clear();
        self.saved_state = self.history.state_id();
        self.current_frame = 0;
        self.active_layer = 0;
        self.playing = false;
        self.canvas = CanvasState::default();
    }

    fn file_dialog() -> rfd::FileDialog {
        rfd::FileDialog::new().add_filter("Omni-Pad project", &[doc_io::FILE_EXTENSION])
    }

    /// Returns false if the user cancelled.
    fn save(&mut self, save_as: bool) -> bool {
        let path = match (&self.path, save_as) {
            (Some(p), false) => p.clone(),
            _ => match Self::file_dialog()
                .set_file_name(format!("Untitled.{}", doc_io::FILE_EXTENSION))
                .save_file()
            {
                Some(p) => p,
                None => return false,
            },
        };
        match doc_io::save(&self.doc, &path) {
            Ok(()) => {
                self.status = format!("Saved {}", path.display());
                self.path = Some(path);
                self.saved_state = self.history.state_id();
                true
            }
            Err(e) => {
                self.status = format!("Save failed: {e}");
                false
            }
        }
    }

    fn open_now(&mut self) {
        let Some(path) = Self::file_dialog().pick_file() else {
            return;
        };
        match doc_io::load(&path) {
            Ok(doc) => {
                self.status = format!("Opened {}", path.display());
                self.replace_document(doc, Some(path));
            }
            Err(e) => self.status = format!("Couldn't open file: {e}"),
        }
    }

    fn request(&mut self, action: Pending, ctx: &egui::Context) {
        if self.is_dirty() {
            self.pending = Some(action);
        } else {
            self.perform(action, ctx);
        }
    }

    fn perform(&mut self, action: Pending, ctx: &egui::Context) {
        match action {
            Pending::New => {
                self.replace_document(Document::default(), None);
                self.status = "New project".into();
            }
            Pending::Open => self.open_now(),
            Pending::Quit => {
                self.allow_close = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
    }

    // ---------------------------------------------------------------- export

    fn start_gif_export(&mut self, scale: f32) {
        if self.export.is_some() {
            return;
        }
        let Some(path) = rfd::FileDialog::new()
            .add_filter("GIF animation", &["gif"])
            .set_file_name("animation.gif")
            .save_file()
        else {
            return;
        };
        let doc = self.doc.clone();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let progress_tx = tx.clone();
            let result = omni_export::export_gif(&doc, &path, scale, |done, total| {
                let _ = progress_tx.send(ExportMsg::Progress(done, total));
            });
            let _ = tx.send(ExportMsg::Done(
                result
                    .map(|()| format!("Exported {}", path.display()))
                    .map_err(|e| format!("GIF export failed: {e}")),
            ));
        });
        self.export = Some(ExportJob {
            rx,
            progress: (0, self.doc.frame_count()),
        });
    }

    fn start_png_export(&mut self) {
        if self.export.is_some() {
            return;
        }
        let Some(dir) = rfd::FileDialog::new().pick_folder() else {
            return;
        };
        let doc = self.doc.clone();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let result = omni_export::export_png_sequence(&doc, &dir, "frame", 1.0);
            let _ = tx.send(ExportMsg::Done(
                result
                    .map(|files| format!("Exported {} PNGs to {}", files.len(), dir.display()))
                    .map_err(|e| format!("PNG export failed: {e}")),
            ));
        });
        self.export = Some(ExportJob {
            rx,
            progress: (0, self.doc.frame_count()),
        });
    }

    fn poll_export(&mut self, ctx: &egui::Context) {
        let Some(job) = &mut self.export else { return };
        let mut finished = None;
        while let Ok(msg) = job.rx.try_recv() {
            match msg {
                ExportMsg::Progress(d, t) => job.progress = (d, t),
                ExportMsg::Done(r) => finished = Some(r),
            }
        }
        if let Some(r) = finished {
            self.status = r.unwrap_or_else(|e| e);
            self.export = None;
        } else {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
    }

    pub fn export_progress(&self) -> Option<(usize, usize)> {
        self.export.as_ref().map(|j| j.progress)
    }

    // ---------------------------------------------------------------- input

    fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        let cmd = |key| KeyboardShortcut::new(Modifiers::COMMAND, key);
        let cmd_shift = |key| KeyboardShortcut::new(Modifiers::COMMAND | Modifiers::SHIFT, key);

        let (undo, redo, save, save_as, open, new) = ctx.input_mut(|i| {
            // Check the longer shortcuts first so Ctrl+Shift+Z isn't eaten by Ctrl+Z.
            let redo = i.consume_shortcut(&cmd_shift(Key::Z)) || i.consume_shortcut(&cmd(Key::Y));
            let undo = i.consume_shortcut(&cmd(Key::Z));
            let save_as = i.consume_shortcut(&cmd_shift(Key::S));
            let save = i.consume_shortcut(&cmd(Key::S));
            let open = i.consume_shortcut(&cmd(Key::O));
            let new = i.consume_shortcut(&cmd(Key::N));
            (undo, redo, save, save_as, open, new)
        });
        if undo {
            self.undo();
        }
        if redo {
            self.redo();
        }
        if save_as {
            self.save(true);
        } else if save {
            self.save(false);
        }
        if open {
            self.request(Pending::Open, ctx);
        }
        if new {
            self.request(Pending::New, ctx);
        }

        // Single-key shortcuts, ignored while typing in a text box.
        if ctx.egui_wants_keyboard_input() {
            return;
        }
        ctx.input(|i| {
            if i.modifiers.any() {
                return;
            }
            if i.key_pressed(Key::B) {
                self.tool = Tool::Brush;
            }
            if i.key_pressed(Key::E) {
                self.tool = Tool::Eraser;
            }
            if i.key_pressed(Key::ArrowLeft) || i.key_pressed(Key::Comma) {
                self.playing = false;
                self.step_frame(-1);
            }
            if i.key_pressed(Key::ArrowRight) || i.key_pressed(Key::Period) {
                self.playing = false;
                self.step_frame(1);
            }
            if i.key_pressed(Key::Space) {
                self.toggle_play();
            }
            if i.key_pressed(Key::O) {
                self.onion.enabled = !self.onion.enabled;
            }
            let size = match self.tool {
                Tool::Brush => &mut self.brush.size,
                Tool::Eraser => &mut self.eraser.size,
            };
            if i.key_pressed(Key::OpenBracket) {
                *size = (*size / 1.25).max(1.0);
            }
            if i.key_pressed(Key::CloseBracket) {
                *size = (*size * 1.25).min(500.0);
            }
        });
    }

    fn advance_playback(&mut self, ctx: &egui::Context) {
        if !self.playing {
            return;
        }
        let frame_time = 1.0 / self.doc.fps.max(1) as f64;
        self.play_clock += ctx.input(|i| i.stable_dt) as f64;
        while self.play_clock >= frame_time {
            self.play_clock -= frame_time;
            if self.current_frame + 1 >= self.doc.frame_count() {
                if self.looping {
                    self.current_frame = 0;
                } else {
                    self.playing = false;
                    break;
                }
            } else {
                self.current_frame += 1;
            }
        }
        ctx.request_repaint();
    }

    fn update_title(&mut self, ctx: &egui::Context) {
        let name = self
            .path
            .as_ref()
            .and_then(|p| p.file_stem())
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Untitled".into());
        let title = format!(
            "{}{} - Omni-Pad {}",
            name,
            if self.is_dirty() { " *" } else { "" },
            env!("CARGO_PKG_VERSION")
        );
        if title != self.last_title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.last_title = title;
        }
    }

    // ---------------------------------------------------------------- ui

    fn menu_bar(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        egui::MenuBar::new().ui(ui, |ui| {
            ui.menu_button("File", |ui| {
                if ui.button("New            Ctrl+N").clicked() {
                    self.request(Pending::New, &ctx);
                }
                if ui.button("Open…          Ctrl+O").clicked() {
                    self.request(Pending::Open, &ctx);
                }
                ui.separator();
                if ui.button("Save           Ctrl+S").clicked() {
                    self.save(false);
                }
                if ui.button("Save As…  Ctrl+Shift+S").clicked() {
                    self.save(true);
                }
                ui.separator();
                ui.menu_button("Export", |ui| {
                    let busy = self.export.is_some();
                    if ui
                        .add_enabled(!busy, egui::Button::new("GIF (full size)…"))
                        .clicked()
                    {
                        self.start_gif_export(1.0);
                    }
                    if ui
                        .add_enabled(!busy, egui::Button::new("GIF (half size)…"))
                        .clicked()
                    {
                        self.start_gif_export(0.5);
                    }
                    if ui
                        .add_enabled(!busy, egui::Button::new("PNG sequence…"))
                        .clicked()
                    {
                        self.start_png_export();
                    }
                });
                ui.separator();
                if ui.button("Quit").clicked() {
                    self.request(Pending::Quit, &ctx);
                }
            });
            ui.menu_button("Edit", |ui| {
                let undo_text = match self.history.undo_label() {
                    Some(l) => format!("Undo {l}   Ctrl+Z"),
                    None => "Undo   Ctrl+Z".into(),
                };
                if ui
                    .add_enabled(
                        self.history.undo_label().is_some(),
                        egui::Button::new(undo_text),
                    )
                    .clicked()
                {
                    self.undo();
                }
                let redo_text = match self.history.redo_label() {
                    Some(l) => format!("Redo {l}   Ctrl+Y"),
                    None => "Redo   Ctrl+Y".into(),
                };
                if ui
                    .add_enabled(
                        self.history.redo_label().is_some(),
                        egui::Button::new(redo_text),
                    )
                    .clicked()
                {
                    self.redo();
                }
            });
            ui.menu_button("View", |ui| {
                if ui.button("Fit canvas to window").clicked() {
                    self.canvas.request_fit();
                }
                if ui.button("Actual size (100%)").clicked() {
                    self.canvas.set_zoom_100();
                }
                ui.checkbox(&mut self.onion.enabled, "Onion skin   O");
            });
            ui.menu_button("Help", |ui| {
                ui.label(format!("Omni-Pad {}", env!("CARGO_PKG_VERSION")));
                ui.separator();
                ui.label("B  brush     E  eraser");
                ui.label("[ ]  brush size");
                ui.label("← →  previous / next frame");
                ui.label("Space  play / pause");
                ui.label("O  onion skin on/off");
                ui.label("Ctrl+click  pick colour");
                ui.label("Scroll  zoom     Middle-drag  pan");
                ui.label("Ctrl+Z / Ctrl+Y  undo / redo");
            });
        });
    }

    fn unsaved_changes_dialog(&mut self, ctx: &egui::Context) {
        let Some(action) = self.pending else { return };
        let mut choice = None;
        let modal = egui::Modal::new(egui::Id::unique("unsaved_changes")).show(ctx, |ui| {
            ui.set_width(320.0);
            ui.heading("Save changes?");
            ui.label("Your project has unsaved changes.");
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui.button("Save").clicked() {
                    choice = Some("save");
                }
                if ui.button("Don't save").clicked() {
                    choice = Some("discard");
                }
                if ui.button("Cancel").clicked() {
                    choice = Some("cancel");
                }
            });
        });
        if modal.should_close() && choice.is_none() {
            choice = Some("cancel");
        }
        match choice {
            Some("save") => {
                self.pending = None;
                if self.save(false) {
                    self.perform(action, ctx);
                }
            }
            Some("discard") => {
                self.pending = None;
                self.perform(action, ctx);
            }
            Some(_) => self.pending = None,
            None => {}
        }
    }
}

impl eframe::App for OmniPadApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();

        // Intercept the window close button if there are unsaved changes.
        if ctx.input(|i| i.viewport().close_requested()) && self.is_dirty() && !self.allow_close {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.pending = Some(Pending::Quit);
        }

        self.poll_export(&ctx);
        // No shortcuts mid-stroke: undoing or switching frames while the pen is down
        // would pull the drawing out from under the brush.
        if self.pending.is_none() && !self.canvas.is_painting() {
            self.handle_shortcuts(&ctx);
        }
        self.advance_playback(&ctx);

        egui::Panel::top("menu").show(ui, |ui| self.menu_bar(ui));
        egui::Panel::bottom("status")
            .exact_size(24.0)
            .show(ui, |ui| panels::status_bar(self, ui));
        egui::Panel::bottom("timeline")
            .resizable(true)
            .default_size(230.0)
            .min_size(150.0)
            .show(ui, |ui| crate::timeline::show(self, ui));
        egui::Panel::left("tools")
            .resizable(false)
            .exact_size(230.0)
            .show(ui, |ui| panels::tools(self, ui));
        egui::Panel::right("layers")
            .resizable(true)
            .default_size(210.0)
            .show(ui, |ui| panels::layers(self, ui));
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(egui::Color32::from_gray(48)))
            .show(ui, |ui| canvas::show(self, ui));

        self.unsaved_changes_dialog(&ctx);
        self.update_title(&ctx);
    }
}
