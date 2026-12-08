# Architecture

## Crates

```
crates/
  omni_core/    Document model, commands, undo history, save/load. No UI, no GPU.
  omni_export/  Renders frames to images (tiny-skia) and writes GIF / PNG sequences.
  omni_pad/     The Windows app: window, canvas, panels (eframe + egui on wgpu).
```

Future crates follow the same pattern: `omni_audio`, `omni_ai`, `omni_scene` (3D),
`omni_render` (GPU brush engine). Each depends on `omni_core`; `omni_pad` wires them together.

## The two rules everything else depends on

### 1. Every edit is a `Command`

The UI never changes the `Document` directly. It builds a `Command` (a plain data enum in
`omni_core::command`) and runs it through `History::execute`. Applying a command returns
its inverse, which is what makes undo/redo work:

```
AddStroke    -> inverse RemoveStroke
DeleteFrame  -> inverse InsertFrame (with the deleted drawings)
```

Commands serialize to JSON (`{"type":"insert_frame","at":3}`). The Claude integration
will expose them as tools, so the AI can do exactly what a user can do, no more, and every
AI action shows up in the undo history.

When adding a feature: add the command variant first, with a test that applying and then
undoing it leaves the document unchanged. Then build the UI on top.

### 2. The document is separate from how it's displayed

`Document` holds only data (layers → frames → strokes). The canvas, the exporter and
(later) the GPU renderer each read it and draw it their own way. This keeps saving,
exporting and the AI simple, and lets the renderer be swapped out without touching
saved files.

## Planned: 2D inside 3D

The long-term model is a scene with a camera. Pure 2D is a straight-on orthographic camera
looking at flat layers. "2D in 3D" places those same layers on planes in a 3D scene beside
imported glTF models. Layer kinds (drawn, vector, rig, 3D model, audio) share the timeline.

## Save format

`.omnipad` files are JSON in v0.1 (`omni_core::io`). `format_version` is checked on load
so newer files are refused with a clear message rather than misread. When projects start
holding images, audio and models, the format becomes a zip (JSON manifest + asset files).
Saves write to a temporary file then rename, so a crash can't corrupt a project.
