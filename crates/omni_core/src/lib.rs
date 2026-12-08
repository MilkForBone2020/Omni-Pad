//! Omni-Pad core: the document model, the command system and undo history.
//!
//! This crate has no UI or GPU code, so it can be tested on its own and reused by
//! the exporter, the future AI integration and any command-line tools.

pub mod command;
pub mod document;
pub mod history;
pub mod io;

pub use command::{Command, CommandError};
pub use document::{Color, Document, Frame, Layer, Point, Stroke, StrokeId};
pub use history::History;
