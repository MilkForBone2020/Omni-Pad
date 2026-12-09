//! Omni-Pad core: the document model, brush engine, command system and undo history.
//!
//! This crate has no UI or GPU code, so it can be tested on its own and reused by
//! the exporter, the future AI integration and any command-line tools.

pub mod brush;
pub mod command;
pub mod document;
pub mod history;
pub mod io;
pub mod raster;

pub use brush::{BlendMode, BrushSettings, BrushStroke, Sample};
pub use command::{Command, CommandError};
pub use document::{Color, Document, Frame, Layer};
pub use history::History;
pub use raster::{RasterImage, TILE_SIZE, Tile, TileCoord};
