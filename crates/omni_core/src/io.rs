//! Saving and loading `.omnipad` project files.
//!
//! v0.1 stores the document as readable JSON. Once projects hold images, audio and 3D
//! models this becomes a zip archive (JSON manifest + asset files), the same idea as
//! Krita's `.kra`. `format_version` lets newer versions keep reading old files.

use std::fs;
use std::io;
use std::path::Path;

use crate::document::{Document, FORMAT_VERSION};

pub const FILE_EXTENSION: &str = "omnipad";

pub fn save(doc: &Document, path: &Path) -> io::Result<()> {
    let json = serde_json::to_string(doc).map_err(io::Error::other)?;
    // Write to a temporary file first, then rename, so a crash mid-save
    // never leaves you with a half-written project.
    let tmp = path.with_extension("omnipad.tmp");
    fs::write(&tmp, json)?;
    fs::rename(&tmp, path)
}

pub fn load(path: &Path) -> io::Result<Document> {
    let text = fs::read_to_string(path)?;
    from_json(&text)
}

pub fn from_json(text: &str) -> io::Result<Document> {
    let mut doc: Document =
        serde_json::from_str(text).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    if doc.format_version > FORMAT_VERSION {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "this file was made by a newer version of Omni-Pad (format {}); please update",
                doc.format_version
            ),
        ));
    }
    doc.validate()
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    Ok(doc)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::{Color, Point, Stroke};

    #[test]
    fn save_and_load_round_trip() {
        let mut doc = Document::default();
        let id = doc.next_stroke_id();
        doc.layers[0].frames[0].strokes.push(Stroke {
            id,
            points: vec![Point::new(1.0, 2.0)],
            color: Color::rgb(10, 20, 30),
            width: 4.0,
        });
        let dir = std::env::temp_dir().join(format!("omnipad-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("test.omnipad");
        save(&doc, &path).unwrap();
        let mut loaded = load(&path).unwrap();
        assert_eq!(loaded, doc);
        // Ids handed out after loading must not collide with existing strokes.
        assert!(loaded.next_stroke_id() > id);
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn rejects_broken_documents() {
        assert!(from_json("{}").is_err());
        let mut doc = Document::default();
        doc.layers.clear();
        let json = serde_json::to_string(&doc).unwrap();
        assert!(from_json(&json).is_err());
    }
}
