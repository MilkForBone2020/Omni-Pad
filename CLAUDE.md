# Notes for AI assistants working on Omni-Pad

- Rust workspace; read `docs/ARCHITECTURE.md` first.
- All document changes go through `omni_core::Command` + `History`. Never mutate
  `Document` from UI code. New features start with a new command variant and a test
  that apply-then-undo restores the document.
- Target platform is Windows (built by GitHub Actions, `.github/workflows/build.yml`).
  Linux backends are enabled only so the app compiles and can be tested in Linux sandboxes.
- The owner is new to Rust (comes from C#/Unity). Keep code readable, comment the
  non-obvious parts, and prefer simple patterns over clever ones.
- Before pushing: `cargo fmt --all`, `cargo clippy --workspace --all-targets`,
  `cargo test --workspace`.
- Drawing is raster (tiled pixels, premultiplied RGBA8) with a dab-based brush engine in
  `omni_core::brush`. Paint changes are `Command::PaintTiles`.
- egui is 0.38: panels are `egui::Panel::top/bottom/left/right(..).show(ui, ..)` and the
  app implements `eframe::App::ui`, not the older `update`.
