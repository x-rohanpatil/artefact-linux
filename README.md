<p align="left">
  <img src="engine/linux/assets/paperfall-wordmark.svg" alt="Paperfall" width="300" />
</p>

# Paperfall (`paperfall`)

> **Disclaimer:** This is an **unofficial**, independent desktop port. It is **not affiliated with, maintained by, or endorsed by** the official [Artefact](https://github.com/ArtefactApp/Artefact) project or its authors.

A native desktop port of [Artefact](https://github.com/ArtefactApp/Artefact), the open-source Android document app. It is built with **Slint** and runs directly on Artefact's Rust document engines: [PdfCraft](https://github.com/storytold/pdfcraft), [WordCraft](https://github.com/storytold/wordcraft), [DeckCraft](https://github.com/storytold/deckcraft), [GridCraft](https://github.com/storytold/gridcraft) and [LightCraft](https://github.com/storytold/lightcraft).

> **Status:** Early prototype. Developed and tested on CachyOS (Arch Linux, Wayland, Hyprland) only. Expect rough edges.

## Download

Prebuilt binaries are available on the [Releases](https://github.com/x-rohanpatil/paperfall/releases) page.

- **Linux (x86_64):** download `paperfall-<tag>-linux-x86_64.tar.gz`, extract it (`tar -xzf paperfall-<tag>-linux-x86_64.tar.gz`), and run `./install.sh` inside the extracted folder.
- **Windows (x86_64):** download `paperfall-<tag>-windows-x86_64.zip`, unzip it, and run `paperfall.exe`. Windows may show a "Windows protected your PC" warning because the app is unsigned — click **More info**, then **Run anyway**.

## What works today

- **PDF:** view, search, text selection, highlight / underline / strikethrough, page tools, outline and bookmarks.
- **Word and rich text** (`.docx`, `.odt`, `.rtf`, `.md`, `.txt`): view and mark up text, undo/redo, save via WordCraft (plain `.md`/`.txt` markup round-trip fidelity is unverified).
- **Excel and CSV** (`.xlsx`, `.ods`, `.csv`): fast grid for large files, in-cell editing with a formula bar, column resize, basic formatting, sorting, live selection stats.
- **PowerPoint** (`.pptx`): slide strip, read-only speaker notes, slide reordering, fullscreen presentation mode with laser pointer.
- **PDF tools:** merge, split, images to PDF, export Office to PDF, protect (AES-256), unlock, and rotate / extract pages.
- **Desk:** recent documents, notes, checklists and sticky notes. Data is stored locally under `~/.config/paperfall` and `~/.local/share/paperfall` (on first run, `settings.json` and `library.json` are copied from `~/.config/artefact` and `~/.local/share/artefact` if present; the old folders are left intact).
- **Desktop integration:** native two-finger pinch zoom on Wayland, Ctrl+scroll zoom, collapsible sidebar, F11 fullscreen reading, native file dialogs through XDG portals.

Everything runs offline. Documents never leave your machine.

## Roadmap

- [ ] PDF compress tool
- [ ] Photo editor UI on top of LightCraft
- [ ] OCR and QR tools
- [ ] Glass effect polish and smoother animations
- [ ] Packaging: icon, PKGBUILD, stripped release binary
- [ ] Windows and macOS builds (Slint is cross-platform, some Linux-only code needs gating first)

## Build and run

Requirements: the Rust toolchain pinned in `engine/rust-toolchain.toml`, plus the usual Wayland / X11 development headers (`fontconfig`, `freetype2`, `libxkbcommon`, `wayland`).

```bash
cd engine
cargo run -p paperfall
```

Optimized build:

```bash
cd engine
cargo build --release -p paperfall
./target/release/paperfall
```

## Changes to upstream code

The core engine crates are used as they are, with one exception: the highlight colour palette in the vendored `engine/vendor/wordcraft-engine` was changed to softer pastel shades. The Linux UI also defines its own pastel `HighlightPalette` in `engine/linux/ui/theme.slint` and maps Word highlights to OOXML highlight names (`yellow`, `brightGreen`, `turquoise`, `pink`, `darkYellow`, `violet`). The Android app code under `android/` is unchanged and is not used by the Linux build.

## Credits and license

- The app design, Rust engine and document crates come from [Artefact](https://github.com/ArtefactApp/Artefact), which is built on [PdfCraft for Android](https://github.com/artcraft-android/pdfcraft-android) by the ArtCraft Team and the engines by storytold. All credit for those goes to them.
- This port is licensed under **MIT OR Apache-2.0**, matching upstream. See `LICENSE-MIT`, `LICENSE-APACHE`, `NOTICE` and `ATTRIBUTION.md`.
