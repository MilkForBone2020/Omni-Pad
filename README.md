# Omni-Pad

A 2D animation tool for Windows that aims to do it all: hand-drawn frame-by-frame, vector
tweening and rigged cutout animation, mixed freely, with 3D scenes to animate inside, a
built-in audio editor, and an AI assistant (Claude) that can work in the app with you.

**Status: v0.2, Krita-style brush engine.** You can paint, animate frame by frame and
export a GIF. Everything else is on the roadmap below.

## Getting the app

You don't need anything installed to build it. GitHub builds it for you:

1. Open the **Actions** tab of this repository.
2. Click the latest green **Build** run.
3. Under **Artifacts**, download **OmniPad-windows**, unzip it and run `OmniPad.exe`.

Tagged versions (e.g. `v0.1.0`) also appear under **Releases**.

> Windows may show a SmartScreen warning the first time because the .exe isn't signed.
> Click **More info → Run anyway**.

## What v0.2 can do

- Paint with a pixel brush engine like Krita's: smooth round brushes, soft edges,
  opacity, flow, smoothing (stabiliser), and pen pressure for size and/or opacity
- Brush presets: Ink pen, Pencil, Marker, Soft brush
- A real eraser that rubs out pixels (soft or hard), not whole lines
- Ctrl+click to pick a colour from the canvas
- Timeline: a row per layer and a cell per frame (filled cells show where there's
  drawing), frame thumbnails, a numbered ruler with a playhead you can drag to scrub,
  and icon buttons for playback and frames. Ctrl+scroll over it to zoom
- Frames: add, duplicate, delete, step through, play back at any FPS, with looping
- Onion skin (previous frames in red, next frames in blue)
- Layers: add, delete, show/hide, rename (double-click, Enter to confirm, Esc to cancel)
- Unlimited undo / redo
- Save / open `.omnipad` projects (with an "unsaved changes" prompt)
- Export a GIF (full or half size) or a PNG sequence
- Zoom (scroll wheel) and pan (middle- or right-drag)

### Shortcuts

| Key | Action |
|---|---|
| B / E | Brush / eraser |
| Ctrl+click | Pick colour |
| [ / ] | Smaller / bigger brush |
| ← / → (or , / .) | Previous / next frame |
| Space | Play / pause |
| O | Onion skin on / off |
| Ctrl+Z / Ctrl+Y | Undo / redo |
| Ctrl+S / Ctrl+Shift+S | Save / save as |
| Ctrl+O / Ctrl+N | Open / new |

## Roadmap

| Milestone | Contents |
|---|---|
| **1. Foundation** ✅ | Window, canvas, command system with undo, save format, frame-by-frame basics, GIF export |
| **2a. Brush engine** ✅ | Tiled raster layers, round dab brushes, pressure, smoothing, pixel eraser, colour picker |
| 2b. More painting | Textured/custom brush tips, fill bucket, selection & transform, smoother zoomed-out view (mipmaps), vector layers |
| 3. Timeline & audio | Holds/exposures, layer groups, audio tracks with waveforms, scrubbing, lip-sync helpers |
| 4. Claude integration | Chat panel; Claude calls the app's commands as tools (make brushes, inspect/fix rigs, batch edits), all undoable |
| 5. Vector & tweening | Vector strokes/shapes, keyframes, easing curves, shape and motion tweens |
| 6. Rigging & cutout | Bones, parenting, inverse kinematics, mesh deformation, mixing with drawn layers |
| 7. 3D scenes | glTF import, 3D camera, drawing layers placed on planes in 3D space |
| 8. Audio editor | Recording, cutting, effects, multitrack mixing, sound creation |
| Ongoing | Auto-updater (Velopack + GitHub Releases), MP4 export (FFmpeg), performance |

## Building it yourself (optional)

Install Rust from <https://rustup.rs>, then:

```
cargo run -p omni_pad            # run a debug build
cargo build --release -p omni_pad
cargo test --workspace
```

See [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) for how the code is organised.
