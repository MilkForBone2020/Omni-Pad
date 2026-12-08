//! Commands: the only way a [`Document`] is changed.
//!
//! Every command, when applied, returns its own *inverse* (the command that undoes it).
//! That gives us undo/redo for free and keeps the design simple:
//!
//! ```text
//! apply(AddStroke)     -> returns RemoveStroke
//! apply(RemoveStroke)  -> returns AddStroke (at the same position)
//! ```
//!
//! Commands are plain data and (de)serialize to JSON, e.g.
//! `{"type":"insert_frame","at":3,"cels":[]}`. This is deliberate: the Claude integration will
//! expose commands as tools, so the AI can only do things you could do yourself, and
//! everything it does lands in the undo history.

use serde::{Deserialize, Serialize};
use std::fmt;

use crate::document::{Document, Frame, Layer, Stroke, StrokeId};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Command {
    /// Add a stroke to a layer's frame. `index: None` puts it on top.
    AddStroke {
        layer: usize,
        frame: usize,
        stroke: Stroke,
        #[serde(default)]
        index: Option<usize>,
    },
    RemoveStroke {
        layer: usize,
        frame: usize,
        stroke_id: StrokeId,
    },
    /// Insert a frame at `at` on every layer. `cels` is either empty (blank frames)
    /// or holds exactly one frame per layer (used by duplicate and by undoing a delete).
    InsertFrame {
        at: usize,
        #[serde(default)]
        cels: Vec<Frame>,
    },
    DeleteFrame {
        at: usize,
    },
    /// Insert a layer at `at` in the stack (0 = bottom). A layer with no frames is filled
    /// with blank frames to match the timeline.
    AddLayer {
        at: usize,
        layer: Layer,
    },
    DeleteLayer {
        at: usize,
    },
    SetLayerVisible {
        layer: usize,
        visible: bool,
    },
    RenameLayer {
        layer: usize,
        name: String,
    },
    SetFps {
        fps: u32,
    },
    /// Several commands applied (and undone) as one step.
    Batch {
        label: String,
        commands: Vec<Command>,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub enum CommandError {
    NoSuchLayer(usize),
    NoSuchFrame(usize),
    NoSuchStroke(StrokeId),
    DuplicateStroke(StrokeId),
    LastLayer,
    LastFrame,
    Invalid(String),
}

impl fmt::Display for CommandError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CommandError::NoSuchLayer(i) => write!(f, "there is no layer {i}"),
            CommandError::NoSuchFrame(i) => write!(f, "there is no frame {i}"),
            CommandError::NoSuchStroke(id) => write!(f, "there is no stroke {}", id.0),
            CommandError::DuplicateStroke(id) => write!(f, "stroke {} already exists", id.0),
            CommandError::LastLayer => write!(f, "can't delete the last layer"),
            CommandError::LastFrame => write!(f, "can't delete the last frame"),
            CommandError::Invalid(msg) => write!(f, "{msg}"),
        }
    }
}

impl std::error::Error for CommandError {}

impl Command {
    /// Human-readable name for menus and the history list ("Undo Add Stroke").
    pub fn label(&self) -> String {
        match self {
            Command::AddStroke { .. } => "Draw Stroke".into(),
            Command::RemoveStroke { .. } => "Erase Stroke".into(),
            Command::InsertFrame { cels, .. } if cels.is_empty() => "Insert Frame".into(),
            Command::InsertFrame { .. } => "Duplicate Frame".into(),
            Command::DeleteFrame { .. } => "Delete Frame".into(),
            Command::AddLayer { .. } => "Add Layer".into(),
            Command::DeleteLayer { .. } => "Delete Layer".into(),
            Command::SetLayerVisible { .. } => "Toggle Layer Visibility".into(),
            Command::RenameLayer { .. } => "Rename Layer".into(),
            Command::SetFps { .. } => "Change Frame Rate".into(),
            Command::Batch { label, .. } => label.clone(),
        }
    }

    /// Apply to `doc` and return the inverse command. On error, `doc` is left unchanged.
    pub fn apply(self, doc: &mut Document) -> Result<Command, CommandError> {
        match self {
            Command::AddStroke {
                layer,
                frame,
                stroke,
                index,
            } => {
                if stroke.points.is_empty() {
                    return Err(CommandError::Invalid("stroke has no points".into()));
                }
                if !(stroke.width.is_finite() && stroke.width > 0.0) {
                    return Err(CommandError::Invalid(
                        "stroke width must be positive".into(),
                    ));
                }
                let id = stroke.id;
                let f = frame_mut(doc, layer, frame)?;
                if f.strokes.iter().any(|s| s.id == id) {
                    return Err(CommandError::DuplicateStroke(id));
                }
                let i = index.unwrap_or(f.strokes.len()).min(f.strokes.len());
                f.strokes.insert(i, stroke);
                Ok(Command::RemoveStroke {
                    layer,
                    frame,
                    stroke_id: id,
                })
            }

            Command::RemoveStroke {
                layer,
                frame,
                stroke_id,
            } => {
                let f = frame_mut(doc, layer, frame)?;
                let i = f
                    .strokes
                    .iter()
                    .position(|s| s.id == stroke_id)
                    .ok_or(CommandError::NoSuchStroke(stroke_id))?;
                let stroke = f.strokes.remove(i);
                Ok(Command::AddStroke {
                    layer,
                    frame,
                    stroke,
                    index: Some(i),
                })
            }

            Command::InsertFrame { at, cels } => {
                if at > doc.frame_count() {
                    return Err(CommandError::NoSuchFrame(at));
                }
                if !cels.is_empty() && cels.len() != doc.layers.len() {
                    return Err(CommandError::Invalid(format!(
                        "expected {} cels (one per layer), got {}",
                        doc.layers.len(),
                        cels.len()
                    )));
                }
                if cels.is_empty() {
                    for l in &mut doc.layers {
                        l.frames.insert(at, Frame::default());
                    }
                } else {
                    for (l, cel) in doc.layers.iter_mut().zip(cels) {
                        l.frames.insert(at, cel);
                    }
                }
                Ok(Command::DeleteFrame { at })
            }

            Command::DeleteFrame { at } => {
                if at >= doc.frame_count() {
                    return Err(CommandError::NoSuchFrame(at));
                }
                if doc.frame_count() == 1 {
                    return Err(CommandError::LastFrame);
                }
                let cels = doc.layers.iter_mut().map(|l| l.frames.remove(at)).collect();
                Ok(Command::InsertFrame { at, cels })
            }

            Command::AddLayer { at, mut layer } => {
                if at > doc.layers.len() {
                    return Err(CommandError::NoSuchLayer(at));
                }
                let n = doc.frame_count();
                if layer.frames.is_empty() {
                    layer.frames = vec![Frame::default(); n];
                } else if layer.frames.len() != n {
                    return Err(CommandError::Invalid(format!(
                        "layer has {} frames but the timeline has {n}",
                        layer.frames.len()
                    )));
                }
                doc.layers.insert(at, layer);
                Ok(Command::DeleteLayer { at })
            }

            Command::DeleteLayer { at } => {
                if at >= doc.layers.len() {
                    return Err(CommandError::NoSuchLayer(at));
                }
                if doc.layers.len() == 1 {
                    return Err(CommandError::LastLayer);
                }
                let layer = doc.layers.remove(at);
                Ok(Command::AddLayer { at, layer })
            }

            Command::SetLayerVisible { layer, visible } => {
                let l = layer_mut(doc, layer)?;
                let old = std::mem::replace(&mut l.visible, visible);
                Ok(Command::SetLayerVisible {
                    layer,
                    visible: old,
                })
            }

            Command::RenameLayer { layer, name } => {
                let l = layer_mut(doc, layer)?;
                let old = std::mem::replace(&mut l.name, name);
                Ok(Command::RenameLayer { layer, name: old })
            }

            Command::SetFps { fps } => {
                if fps == 0 || fps > 240 {
                    return Err(CommandError::Invalid(
                        "fps must be between 1 and 240".into(),
                    ));
                }
                let old = std::mem::replace(&mut doc.fps, fps);
                Ok(Command::SetFps { fps: old })
            }

            Command::Batch { label, commands } => {
                let mut inverses = Vec::with_capacity(commands.len());
                for cmd in commands {
                    match cmd.apply(doc) {
                        Ok(inv) => inverses.push(inv),
                        Err(e) => {
                            // Roll back what we did so far, so a failed batch changes nothing.
                            for inv in inverses.into_iter().rev() {
                                inv.apply(doc)
                                    .expect("inverse of a just-applied command must apply");
                            }
                            return Err(e);
                        }
                    }
                }
                inverses.reverse();
                Ok(Command::Batch {
                    label,
                    commands: inverses,
                })
            }
        }
    }
}

fn layer_mut(doc: &mut Document, layer: usize) -> Result<&mut Layer, CommandError> {
    doc.layers
        .get_mut(layer)
        .ok_or(CommandError::NoSuchLayer(layer))
}

fn frame_mut(doc: &mut Document, layer: usize, frame: usize) -> Result<&mut Frame, CommandError> {
    layer_mut(doc, layer)?
        .frames
        .get_mut(frame)
        .ok_or(CommandError::NoSuchFrame(frame))
}
