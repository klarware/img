# Klar Img

A clean, fast, zero-telemetry cross-platform image viewer built in Rust under [klarware](https://github.com/klarware).

## Architecture

- **`crates/klar-img-core`** — Pure Rust image viewing engine (zero GUI dependencies):
  - Image decoding (PNG & JPEG for v0.1; designed to expand to all common formats)
  - Lossless 90° rotation & horizontal/vertical flip
  - Viewport zoom, pan, fit-to-window, and folder gallery navigation
  - Zero-dependency rotating diagnostic logger & panic hook
- **`crates/klar-img-gui`** — Cross-platform `iced` GUI frontend with pan/zoom canvas, transparency checkerboard, async file picker, and drag-and-drop
- **`crates/klar-img`** — CLI binary with Windows GUI subsystem and embedded icon

## Usage

```bash
# Run on Linux / WSL
just run path/to/image.png

# Cross-compile and run natively on Windows
just run-win path/to/image.png

# Format, lint, and test
just check
```
