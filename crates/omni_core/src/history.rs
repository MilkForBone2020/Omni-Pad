//! Undo / redo history.

use crate::command::{Command, CommandError};
use crate::document::Document;

struct Entry {
    label: String,
    /// The command that, when applied, moves the document to the other side of this entry.
    command: Command,
}

pub struct History {
    undo: Vec<Entry>,
    redo: Vec<Entry>,
    limit: usize,
    /// Increases on every change (including undo/redo). Compare against a saved value
    /// to know whether there are unsaved changes.
    revision: u64,
    /// Revision a given stack depth corresponds to, so undoing back to the saved
    /// state counts as "clean" again.
    revisions: Vec<u64>,
}

impl Default for History {
    fn default() -> Self {
        History::new(500)
    }
}

impl History {
    /// `limit` = maximum number of undo steps kept.
    pub fn new(limit: usize) -> Self {
        History {
            undo: Vec::new(),
            redo: Vec::new(),
            limit: limit.max(1),
            revision: 0,
            revisions: vec![0],
        }
    }

    /// Apply a command to the document and record it for undo.
    pub fn execute(&mut self, doc: &mut Document, command: Command) -> Result<(), CommandError> {
        let label = command.label();
        let inverse = command.apply(doc)?;
        self.undo.push(Entry {
            label,
            command: inverse,
        });
        self.redo.clear();
        self.revision += 1;
        self.revisions.truncate(self.undo.len());
        self.revisions.push(self.revision);
        if self.undo.len() > self.limit {
            self.undo.remove(0);
            self.revisions.remove(0);
        }
        Ok(())
    }

    /// Undo the last change. Returns its label, or `None` if there was nothing to undo.
    pub fn undo(&mut self, doc: &mut Document) -> Option<String> {
        let entry = self.undo.pop()?;
        match entry.command.apply(doc) {
            Ok(redo) => {
                self.redo.push(Entry {
                    label: entry.label.clone(),
                    command: redo,
                });
                Some(entry.label)
            }
            Err(e) => {
                // Should never happen; if it does, history no longer matches the document.
                eprintln!("undo failed ({e}); clearing history");
                self.clear();
                None
            }
        }
    }

    /// Redo the last undone change. Returns its label.
    pub fn redo(&mut self, doc: &mut Document) -> Option<String> {
        let entry = self.redo.pop()?;
        match entry.command.apply(doc) {
            Ok(undo) => {
                self.undo.push(Entry {
                    label: entry.label.clone(),
                    command: undo,
                });
                Some(entry.label)
            }
            Err(e) => {
                eprintln!("redo failed ({e}); clearing history");
                self.clear();
                None
            }
        }
    }

    pub fn undo_label(&self) -> Option<&str> {
        self.undo.last().map(|e| e.label.as_str())
    }

    pub fn redo_label(&self) -> Option<&str> {
        self.redo.last().map(|e| e.label.as_str())
    }

    /// An id for the current document state. Equal ids mean identical documents.
    pub fn state_id(&self) -> u64 {
        // Map the current stack depth back to the revision recorded for it.
        let depth = self.undo.len();
        self.revisions
            .get(depth)
            .copied()
            .unwrap_or(u64::MAX - depth as u64)
    }

    pub fn clear(&mut self) {
        self.undo.clear();
        self.redo.clear();
        self.revision += 1;
        self.revisions = vec![self.revision];
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::{Color, Point, Stroke};

    fn stroke(doc: &mut Document) -> Stroke {
        Stroke {
            id: doc.next_stroke_id(),
            points: vec![Point::new(1.0, 1.0), Point::new(5.0, 5.0)],
            color: Color::BLACK,
            width: 3.0,
        }
    }

    #[test]
    fn undo_redo_stroke() {
        let mut doc = Document::default();
        let mut h = History::default();
        let s = stroke(&mut doc);
        let clean = h.state_id();
        h.execute(
            &mut doc,
            Command::AddStroke {
                layer: 0,
                frame: 0,
                stroke: s.clone(),
                index: None,
            },
        )
        .unwrap();
        assert_eq!(doc.layers[0].frames[0].strokes, vec![s.clone()]);
        assert_ne!(h.state_id(), clean);

        assert_eq!(h.undo(&mut doc).as_deref(), Some("Draw Stroke"));
        assert!(doc.layers[0].frames[0].strokes.is_empty());
        assert_eq!(h.state_id(), clean, "undoing back to start is clean again");

        h.redo(&mut doc);
        assert_eq!(doc.layers[0].frames[0].strokes, vec![s]);
    }

    #[test]
    fn delete_frame_restores_contents_on_undo() {
        let mut doc = Document::default();
        let mut h = History::default();
        h.execute(
            &mut doc,
            Command::InsertFrame {
                at: 1,
                cels: vec![],
            },
        )
        .unwrap();
        let s = stroke(&mut doc);
        h.execute(
            &mut doc,
            Command::AddStroke {
                layer: 0,
                frame: 1,
                stroke: s,
                index: None,
            },
        )
        .unwrap();
        let before = doc.clone();
        h.execute(&mut doc, Command::DeleteFrame { at: 1 }).unwrap();
        assert_eq!(doc.frame_count(), 1);
        h.undo(&mut doc);
        assert_eq!(doc, before);
    }

    #[test]
    fn cannot_delete_last_frame_or_layer() {
        let mut doc = Document::default();
        let mut h = History::default();
        assert_eq!(
            h.execute(&mut doc, Command::DeleteFrame { at: 0 }),
            Err(CommandError::LastFrame)
        );
        assert_eq!(
            h.execute(&mut doc, Command::DeleteLayer { at: 0 }),
            Err(CommandError::LastLayer)
        );
        assert!(h.undo_label().is_none());
    }

    #[test]
    fn failed_batch_changes_nothing() {
        let mut doc = Document::default();
        let mut h = History::default();
        let s = stroke(&mut doc);
        let before = doc.clone();
        let result = h.execute(
            &mut doc,
            Command::Batch {
                label: "Test".into(),
                commands: vec![
                    Command::AddStroke {
                        layer: 0,
                        frame: 0,
                        stroke: s,
                        index: None,
                    },
                    Command::DeleteLayer { at: 7 },
                ],
            },
        );
        assert!(result.is_err());
        assert_eq!(doc, before);
    }

    #[test]
    fn commands_round_trip_as_json() {
        // This is the format the AI assistant will send.
        let json = r#"{"type":"insert_frame","at":1}"#;
        let cmd: Command = serde_json::from_str(json).unwrap();
        assert_eq!(
            cmd,
            Command::InsertFrame {
                at: 1,
                cels: vec![]
            }
        );
        let mut doc = Document::default();
        cmd.apply(&mut doc).unwrap();
        assert_eq!(doc.frame_count(), 2);
    }
}
