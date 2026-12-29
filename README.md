<p align="left">
  <img src="engine/linux/assets/paperfall-wordmark.svg" alt="Paperfall" width="300" />
</p>

# Paperfall

[![Latest Release](https://img.shields.io/github/v/release/x-rohanpatil/paperfall)](https://github.com/x-rohanpatil/paperfall/releases/latest)
![Platform](https://img.shields.io/badge/platform-Linux%20%7C%20Windows-2563eb)
![License](https://img.shields.io/badge/license-MIT%20%2F%20Apache--2.0-16a34a)
![Built with](https://img.shields.io/badge/built%20with-Rust%20%2B%20Slint-ea580c)

**Paperfall** is a fast, offline desktop suite for PDF, Word, Excel, PowerPoint, and notes — built with **Rust** and **Slint**. No Electron, no cloud, zero telemetry. Everything runs locally and your documents never leave your machine.

> **Early Release & Feedback (`v1.1`):** Paperfall is an early `v1.1` release, so expect rough edges. If you run into a bug or have a feature request, please open a [GitHub Issue](https://github.com/x-rohanpatil/paperfall/issues) with your OS (**Linux** or **Windows**) and steps to reproduce.

## Download & Installation

Prebuilt binaries for **Linux (x86_64)** and **Windows 10/11 (x86_64)** are available on the [Releases](https://github.com/x-rohanpatil/paperfall/releases) page (along with `.sha256` checksums).

### Linux (x86_64)

1. Download `paperfall-<tag>-linux-x86_64.tar.gz` from [Releases](https://github.com/x-rohanpatil/paperfall/releases).
2. Extract and run the installer:
   ```bash
   tar -xzf paperfall-<tag>-linux-x86_64.tar.gz
   cd paperfall-<tag>-linux-x86_64
   ./install.sh
   ```
3. Launch **Paperfall** from your application launcher or run `paperfall` (make sure `~/.local/bin` is in your `PATH`).

### Windows 10/11 (x86_64)

1. Download `paperfall-<tag>-windows-x86_64.zip` from [Releases](https://github.com/x-rohanpatil/paperfall/releases).
2. Unzip the archive to a folder of your choice.
3. Run `paperfall.exe`.

> **SmartScreen notice:** Because Windows builds are currently unsigned, Windows may display a **"Windows protected your PC"** warning. Click **More info**, then **Run anyway**.

## Features

- **PDF:** view, search, text selection, highlight / underline / strikethrough, page tools, outline, and bookmarks.
- **Word and rich text** (`.docx`, `.odt`, `.rtf`, `.md`, `.txt`): view and mark up text, undo/redo, and save (plain `.md`/`.txt` markup round-trip fidelity is unverified).
- **Excel and CSV** (`.xlsx`, `.ods`, `.csv`): fast grid for large files, in-cell editing with a formula bar, column resize, basic formatting, sorting, and live selection stats.
- **PowerPoint** (`.pptx`): slide strip, read-only speaker notes, slide reordering, and fullscreen presentation mode with laser pointer.
- **PDF tools:** merge, split, images to PDF, export Office to PDF, protect (AES-256), unlock, and rotate / extract pages.
- **Desk & notes:** recent documents, notes, checklists, and sticky notes stored locally (`~/.config/paperfall` and `~/.local/share/paperfall` on Linux; `%APPDATA%\paperfall` and `%LOCALAPPDATA%\paperfall` on Windows).
- **Desktop integration:** Ctrl+scroll zoom, collapsible sidebar, `F11` fullscreen reading, native file dialogs (XDG portals on Linux, native Win32 dialogs on Windows), and native two-finger pinch zoom on Wayland.

## Roadmap

- [x] Native Linux (x86_64) build
- [x] Native Windows 10/11 (x86_64) build
- [x] Release packaging: app icons, stripped Linux binary, Windows `.zip`, and SHA-256 checksums
- [ ] Code signing for Windows builds
- [ ] Arch Linux `PKGBUILD`
- [ ] macOS builds
- [ ] PDF compress tool
- [ ] Photo editor UI on top of LightCraft
- [ ] OCR and QR tools
- [ ] Glass effect polish and smoother animations

## Build from Source

Install the Rust toolchain pinned in `engine/rust-toolchain.toml`.

- **Linux:** install the Wayland / X11 development headers (`pkg-config`, `fontconfig`, `freetype2`, `libxkbcommon`, `wayland`, `libx11`, `libxcb`, `mesa`, `dbus`).
- **Windows:** install the MSVC C++ build tools (Visual Studio Build Tools with the Desktop development with C++ workload).

```bash
cd engine
cargo run -p paperfall
```

Optimized release build:

```bash
cd engine
cargo build --release -p paperfall --locked
```

The binary is written to `engine/target/release/paperfall` (or `paperfall.exe` on Windows).

## Credits & License

Paperfall builds on [Artefact](https://github.com/ArtefactApp/Artefact) (which in turn builds on [PdfCraft for Android](https://github.com/artcraft-android/pdfcraft-android) by the ArtCraft Team) and the open-source Rust document engines by [storytold](https://github.com/storytold): [PdfCraft](https://github.com/storytold/pdfcraft), [WordCraft](https://github.com/storytold/wordcraft), [DeckCraft](https://github.com/storytold/deckcraft), [GridCraft](https://github.com/storytold/gridcraft), and [LightCraft](https://github.com/storytold/lightcraft). Many thanks to their authors and contributors.

The only modification to the vendored engine crates is a softer pastel highlight colour palette in `engine/vendor/wordcraft-engine`.

Paperfall is dual-licensed under **MIT OR Apache-2.0**. See [LICENSE-MIT](LICENSE-MIT), [LICENSE-APACHE](LICENSE-APACHE), [NOTICE](NOTICE), and [ATTRIBUTION.md](ATTRIBUTION.md) for full license texts and third-party asset attributions.
