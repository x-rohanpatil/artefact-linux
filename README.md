# Artefact for Linux (`artefact-linux`)

> **Disclaimer:** This is an **unofficial**, independent Linux desktop port and is **not affiliated with, maintained by, or endorsed by** the official [Artefact](https://github.com/Chethan616/Artefact) project or its authors. The project name is temporary while in early development.

A native Linux desktop port of [Artefact](https://github.com/Chethan616/Artefact), built with **Slint** and powered directly by Artefact's pure Rust document engine (`PdfCraft`, `WordCraft`, `DeckCraft`, `GridCraft`, and `LightCraft`).

> **Status:** Early working prototype (Phases 1 & 2 complete). Tested on CachyOS (Arch Linux / Wayland / Hyprland).

## Features Currently Working
- **Offline Rust Core:** Direct native integration with Artefact's Rust engine (`engine/mobile` linked directly with zero FFI overhead).
- **Document Viewer & Workbench:** Open and view PDFs, Word documents (`.docx`, `.doc`, `.odt`, `.rtf`), spreadsheets (`.xlsx`, `.xls`, `.ods`, `.csv`), and slides (`.pptx`) with zoom, search, bookmarks, comments, and highlight export.
- **Desk Dashboard, Notes & Checklists:** Local XDG persistence (`~/.config/artefact` and `~/.local/share/artefact`) with live Markdown preview and interactive task lists.
- **Native Wayland Support:** XDG Desktop Portals (`ashpd`) for native file/folder pickers and Wayland clipboard support.

## Roadmap / Known Gaps
- [ ] Trackpad pinch-to-zoom (`winit` gesture handling) and smooth kinetic scrolling
- [ ] Collapsible / distraction-free full-screen reading mode
- [ ] Cursor-based on-canvas PDF text selection, annotations, and inline DOCX editing
- [ ] Full parity with mobile PDF/image tools (PhotoEditor UI, page tools, OCR)
- [ ] True backdrop blur / glass reflections

## Build & Run from Source (Linux)

### Prerequisites
- Rust toolchain (pinned in `engine/rust-toolchain.toml`)
- Standard Wayland / X11 development headers (`fontconfig`, `freetype2`, `libxkbcommon`, `wayland`)

### Run
```bash
cd engine
cargo run -p artefact-linux
```

### Build Optimized Release Binary
```bash
cd engine
cargo build --release -p artefact-linux
./target/release/artefact-linux
```

## Credits & License
- **Upstream Project & Rust Engine:** Built on [Artefact](https://github.com/Chethan616/Artefact) by the ArtefactApp / ArtCraft Team and storytold's document engines.
- **License:** Dual-licensed under the **MIT License** or **Apache License 2.0**, matching the upstream repository. See `LICENSE-MIT`, `LICENSE-APACHE`, `NOTICE`, and `ATTRIBUTION.md` for full details.
