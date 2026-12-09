# Architecture

## Crates

```
crates/
  omni_core/    Document model, raster tiles, brush engine, commands, undo, save/load.
                No UI, no GPU.
  omni_export/  Composites frames to images and writes GIF / PNG sequences.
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
PaintTiles   -> inverse PaintTiles (holding the tiles it replaced)
DeleteFrame  -> inverse InsertFrame (with the deleted drawings)
```

Commands serialize to JSON (`{"type":"insert_frame","at":3}`). The Claude integration
will expose them as tools, so the AI can do exactly what a user can do, no more, and every
AI action shows up in the undo history.

When adding a feature: add the command variant first, with a test that applying and then
undoing it leaves the document unchanged. Then build the UI on top.

### 2. The document is separate from how it's displayed

`Document` holds only data (layers → frames → pixel images). The canvas, the exporter and
(later) the GPU renderer each read it and draw it their own way. This keeps saving,
exporting and the AI simple, and lets the renderer be swapped out without touching
saved files.

## Painting (raster layers)

Each frame of a layer is a `RasterImage`: a sparse map of 128×128 tiles of premultiplied
RGBA8 pixels (`omni_core::raster`). Empty tiles aren't stored. Tile data is shared
copy-on-write (`Arc`), so duplicating frames and keeping undo copies is cheap.

The brush engine (`omni_core::brush`) works like Krita's pixel brush:

1. Pointer samples (position + pressure) are smoothed by a simple stabiliser.
2. Round dabs are stamped along the path at a spacing of ~8% of the diameter.
3. Dabs accumulate into a per-stroke coverage mask, so overlapping dabs don't darken a
   translucent stroke.
4. On release, the mask is blended onto the layer's tiles and becomes one `PaintTiles`
   command. The eraser is the same engine with "erase" blending.

On screen (`omni_pad::canvas`), each visible layer's frame is one GPU texture, cached by
the image's `generation` number. While painting, only the tiles the stroke changed are
re-composited and patched into the texture (`set_partial`).

Pen pressure comes from egui `Touch` events (`force`). On Windows, winit reports pen
input through the pointer API as touch events with pressure.

## Planned: 2D inside 3D

The long-term model is a scene with a camera. Pure 2D is a straight-on orthographic camera
looking at flat layers. "2D in 3D" places those same layers on planes in a 3D scene beside
imported glTF models. Layer kinds (drawn, vector, rig, 3D model, audio) share the timeline.

## Save format

`.omnipad` files are zip archives (`omni_core::io`): `document.json` (structure),
`images.json` (which PNG belongs to which layer/frame and where) and one PNG per non-empty
layer-frame, cropped to the painted area. `format_version` is checked on load so newer
files are refused with a clear message. v0.1 stroke files (plain JSON) are refused too.
Saves write to a temporary file then rename, so a crash can't corrupt a project.
