# Paperfall Performance & Binary Size Audit

Read-only audit of `paperfall` (`engine/linux`, commit `69789623`) with real measurements captured on this machine. No application code was changed, and no tests or clippy runs were executed.

## Environment & Methodology

- **OS:** Windows Build 26300.10253 (`DisplayVersion 26H2`, `Microsoft Windows NT 10.0.26300.0`; registry `ProductName` reports `Windows 10 Home`)
- **CPU:** 13th Gen Intel Core i9-13900H @ 2995 MHz (20 logical processors)
- **RAM:** 31.75 GiB total (~7.25 GiB free at audit start)
- **Toolchain:** `rustc 1.101.0 (4fe83d837 2026-12-22)`, `cargo 1.101.0 (6b5fa4792 2026-12-16)`, MSVC Build Tools 2022 (`14.44.35207`)
- **UI Backend:** Slint `1.19.1`, `FemtoVG renderer with OpenGL backend` (PE subsystem `2` = GUI)
- **Release Profile (`engine/Cargo.toml`):** `lto = "thin"`, `codegen-units = 1`, default `opt-level = 3`, default `panic = "unwind"`
- **Fixtures (synthetic, generated outside the repo):**
  - `sample-50.pdf` — 234,783 B, 50 pages (US Letter 612×792 pt, Helvetica/Helvetica-Bold text + vector bar charts)
  - `sample.docx` — 1,100 B (60 paragraphs)
  - `sample.xlsx` — 10,541 B (200 rows × 15 cols)
  - `sample.pptx` — 3,728 B (5 slides, 16:9)
  - `sample.md` — 4,953 B (80 list items)
- **Profile isolation:** Runtime runs used clean temporary `APPDATA` / `LOCALAPPDATA` directories so user data was untouched.
- **Window targeting:** `$p.MainWindowHandle` can resolve to winit's 16×16 `Winit Thread Event Target` helper window; all measurements targeted the real 1376×899 top-level window (1360×860 client area) via `EnumWindows` and verified state with `PrintWindow` screenshots.
- **Frame timing:** Collected via Slint's built-in `SLINT_DEBUG_PERFORMANCE=refresh_lazy,console` and `refresh_full_speed,console` (reported once per second; `frame_ms = 1000 / fps`).
- **Memory metrics:** Win32 `GetProcessMemoryInfo` (`PROCESS_MEMORY_COUNTERS_EX2`), reporting Working Set (`WS`), **Private Working Set (`PWS`)**, Private Commit (`Private`), and Peak Working Set (`PeakWS`).

---

## 1. Release Binary Size & Per-Crate Breakdown

### PE Section Layout (`engine/target/release/paperfall.exe`)

| Section | Pre-bloat build | `cargo bloat` build | % of `bloat` file | Notes |
|---|---:|---:|---:|---|
| `.text` | 96,507,904 B (92.04 MiB) | 97,030,144 B (92.54 MiB) | 72.1% | Executable machine code |
| `.rdata` | 34,260,992 B (32.67 MiB) | 34,220,544 B (32.64 MiB) | 25.4% | Embedded fonts, CMaps, images, tables, strings |
| `.pdata` | 2,884,608 B (2.75 MiB) | 2,905,088 B (2.77 MiB) | 2.2% | x64 unwind tables (`panic = "unwind"`) |
| `.reloc` | 320,512 B (0.31 MiB) | 323,072 B (0.31 MiB) | 0.2% | Base relocations |
| `.data` | 35,328 B (0.03 MiB) | 35,840 B (0.03 MiB) | 0.0% | Mutable globals (`VirtSize` ~62 KiB) |
| `.rsrc` | 14,848 B (0.01 MiB) | 14,848 B (0.01 MiB) | 0.0% | Embedded `paperfall.ico` |
| **Total `.exe`** | **134,025,216 B (127.82 MiB)** | **134,530,560 B (128.30 MiB)** | **100.0%** | Separate `.pdb`: 14.38 MiB (pre-bloat) / 1,026.88 MiB (`bloat`) |

### `cargo bloat --release -p paperfall --crates -n 0 --wide`

Installed `cargo-bloat v0.12.1` and ran it from `engine/` in the MSVC Build Tools x64 environment. Parsed crate rows sum to **91.74 MiB** across **418 rows** (remaining ~0.80 MiB of the 92.5 MiB `.text` section is alignment padding / thunks).

#### Top 30 Individual Crates

| File % | `.text` % | Size | Crate |
|---:|---:|---:|---|
| 8.1% | 11.3% | 10.4 MiB | `std` |
| 4.1% | 5.7% | 5.3 MiB | `paperfall` |
| 3.9% | 5.4% | 5.0 MiB | `gridcraft_engine` |
| 3.5% | 4.8% | 4.5 MiB | `i_slint_core` |
| 2.8% | 3.8% | 3.5 MiB | `wordcraft_engine` |
| 2.3% | 3.2% | 3.0 MiB | `boa_engine` |
| 2.1% | 3.0% | 2.7 MiB | `pdfcraft_automation` |
| 2.0% | 2.8% | 2.6 MiB | `wordcraft_formats` |
| 1.9% | 2.6% | 2.4 MiB | `wordcraft_doc` |
| 1.5% | 2.0% | 1.9 MiB | `serde_core` |
| 1.4% | 2.0% | 1.8 MiB | `rten` |
| 1.4% | 2.0% | 1.8 MiB | `image` |
| 1.4% | 2.0% | 1.8 MiB | `wordcraft_docx` |
| 1.2% | 1.7% | 1.6 MiB | `boa_parser` |
| 1.1% | 1.6% | 1.5 MiB | `image_webp` |
| 1.0% | 1.4% | 1.3 MiB | `gridcraft_xlsx` |
| 1.0% | 1.4% | 1.3 MiB | `pdfcraft_edit` |
| 1.0% | 1.3% | 1.2 MiB | `deckcraft_pptx` |
| 1.0% | 1.3% | 1.2 MiB | `wordcraft_layout` |
| 0.9% | 1.3% | 1.2 MiB | `skrifa` |
| 0.9% | 1.3% | 1.2 MiB | `zune_jpeg` |
| 0.9% | 1.3% | 1.2 MiB | `serde_json` |
| 0.7% | 1.0% | 907.4 KiB | `harfrust` |
| 0.6% | 0.9% | 829.8 KiB | `read_fonts` |
| 0.6% | 0.8% | 798.1 KiB | `gridcraft_functions` |
| 0.6% | 0.8% | 797.8 KiB | `pdfcraft_engine` |
| 0.6% | 0.8% | 761.5 KiB | `craft_proof` |
| 0.6% | 0.8% | 755.6 KiB | `pdfcraft_forms` |
| 0.6% | 0.8% | 745.6 KiB | `hayro_interpret` |
| 0.6% | 0.8% | 744.1 KiB | `pdfcraft_create` |

#### Crate-Family Rollup (91.74 MiB parsed `.text`)

| Family | `.text` Size | Share of Parsed `.text` |
|---|---:|---:|
| `wordcraft_*` + `craft_proof` | 13.10 MiB | 14.3% |
| `pdfcraft_*` | 11.78 MiB | 12.8% |
| `std` (`core`/`alloc`/`std`) | 10.40 MiB | 11.3% |
| `gridcraft_*` | 8.64 MiB | 9.4% |
| `slint` / `femtovg` / `winit` / `usvg` / 2D | 7.08 MiB | 7.7% |
| `image` / `webp` / `jpeg` / `tiff` / `moxcms` / `png` / deflate | 6.18 MiB | 6.7% |
| `paperfall` (app + compiled Slint UI) | 5.30 MiB | 5.8% |
| `boa_*` (JS engine) | 5.24 MiB | 5.7% |
| Fonts/shaping (`skrifa`, `harfrust`, `read_fonts`, `rustybuzz`, `write_fonts`, etc.) | 3.58 MiB | 3.9% |
| `hayro*` / `vello*` / `lopdf` / `krilla` / `kurbo` | 3.43 MiB | 3.7% |
| `serde*` | 3.35 MiB | 3.6% |
| `deckcraft_*` | 3.03 MiB | 3.3% |
| `rten*` / `ocrs` (OCR ML runtime; models not bundled) | 2.81 MiB | 3.1% |
| `ratex_*` (math typesetting) | 0.75 MiB | 0.8% |
| `regex*` | 0.69 MiB | 0.8% |
| `rayon*` | 0.55 MiB | 0.6% |
| Crypto (`aws_lc`, `aes`, `sha`, `ed25519`, etc.) | 0.53 MiB | 0.6% |
| `artefact` (`artefact-mobile`) | 0.26 MiB | 0.3% |
| `icu_*` / `idna` / `url` / `unicode*` | 0.21 MiB | 0.2% |
| `lightcraft_*` | ~0.00 MiB | 0.0% (mostly dead-stripped / `lightcraft_meta` 3.6 KiB) |
| Other (`fearless_simd` 425.5 KiB, `regress` 275.4 KiB, `hashbrown` 246.4 KiB, `cfb`, `zopfli`, `craft_print`, `resvg`, etc.) | 4.83 MiB | 5.3% |

Notable unused/lightly-used PDF & ML modules linked into `.text` via `pdfcraft-engine` (`engine/crates/engine/Cargo.toml`): `boa_*` (5.24 MiB) + `pdfcraft_js` (444.1 KiB) + `regress` (275.4 KiB), `rten*` + `ocrs` (2.81 MiB) + `pdfcraft_ocr` (17.6 KiB), `pdfcraft_xfa` (690.3 KiB), `pdfcraft_sign` (573.5 KiB), `pdfcraft_redact` (415.1 KiB), `pdfcraft_a11y` (322.0 KiB), `pdfcraft_optimize` (214.0 KiB), `pdfcraft_preflight` (109.6 KiB), `pdfcraft_print` (86.4 KiB), `pdfcraft_audit` (61.1 KiB), `pdfcraft_compare` (25.4 KiB).

---

## 2. Bundled Fonts, Images & Other Embedded Assets

Every embedded asset below was verified by searching `.rdata` of `paperfall.exe` for a 64-byte slice taken at the midpoint (`len / 2`) of each source file.

### Bundled TrueType Fonts

| Asset | File Size | Copies in `.rdata` | Bytes in `.rdata` | Wasted Duplicate Bytes | Where Embedded |
|---|---:|---:|---:|---:|---|
| `engine/assets/fonts/Inter-Regular.ttf` | 411,640 B | **3** | 1,234,920 B | 823,280 B | `app.slint:4`, `crates/fonts/src/craft.rs:163`, `vendor/wordcraft-fonts/src/fontdb/face.rs:26` |
| `engine/assets/fonts/Inter-Medium.ttf` | 417,300 B | **2** | 834,600 B | 417,300 B | `app.slint:5`, `wordcraft-fonts/src/fontdb/face.rs:27` |
| `engine/assets/fonts/Inter-SemiBold.ttf` | 419,744 B | **3** | 1,259,232 B | 839,488 B | `app.slint:6`, `crates/fonts/src/craft.rs:165`, `wordcraft-fonts/src/fontdb/face.rs:28` |
| `engine/assets/fonts/JetBrainsMono-Regular.ttf` | 270,224 B | **2** | 540,448 B | 270,224 B | `app.slint:7`, `wordcraft-fonts/src/fontdb/face.rs:29` |
| `engine/assets/fonts/SourceSans3-Regular.ttf` | 431,196 B | **2** | 862,392 B | 431,196 B | `vendor/gridcraft-pdf/src/embed.rs:26`, `wordcraft-fonts/src/fontdb/face.rs:17` |
| `engine/assets/fonts/SourceSans3-Bold.ttf` | 428,176 B | **2** | 856,352 B | 428,176 B | `vendor/gridcraft-pdf/src/embed.rs:27`, `wordcraft-fonts/src/fontdb/face.rs:19` |
| `engine/assets/fonts/SourceSans3-It.ttf` | 315,812 B | **2** | 631,624 B | 315,812 B | `vendor/gridcraft-pdf/src/embed.rs:28`, `wordcraft-fonts/src/fontdb/face.rs:20` |
| `engine/assets/fonts/SourceSans3-Semibold.ttf` | 425,904 B | 1 | 425,904 B | 0 B | `wordcraft-fonts/src/fontdb/face.rs:18` |
| `engine/assets/fonts/SourceSerif4-Regular.ttf` | 261,868 B | 1 | 261,868 B | 0 B | `wordcraft-fonts/src/fontdb/face.rs:21` |
| `engine/assets/fonts/SourceSerif4-Bold.ttf` | 271,568 B | 1 | 271,568 B | 0 B | `wordcraft-fonts/src/fontdb/face.rs:24` |
| `engine/assets/fonts/SourceSerif4-Semibold.ttf` | 272,088 B | 1 | 272,088 B | 0 B | `wordcraft-fonts/src/fontdb/face.rs:23` |
| `engine/assets/fonts/SourceSerif4-It.ttf` | 187,808 B | 1 | 187,808 B | 0 B | `wordcraft-fonts/src/fontdb/face.rs:22` |
| `engine/assets/fonts/SourceSerif4-BoldIt.ttf` | 191,832 B | 1 | 191,832 B | 0 B | `wordcraft-fonts/src/fontdb/face.rs:25` |
| `engine/assets/fonts/DancingScript.ttf` | 133,636 B | 1 | 133,636 B | 0 B | `crates/fonts/src/script.rs:9` |
| `engine/linux/assets/fonts/outfit.ttf` | 110,884 B | 1 | 110,884 B | 0 B | `app.slint:8` |
| **Total TTF (15 unique files)** | **4,549,680 B (4.34 MiB)** | — | **8,075,156 B (7.70 MiB)** | **3,525,476 B (3.36 MiB)** | MSVC did not fold cross-crate/Slint font copies |

### Bundled Images, Icons & Non-Font Assets

| Asset(s) | On-Disk Size | Dimensions | Decoded RGBA | In Binary? |
|---|---:|---|---:|---|
| `engine/linux/assets/wallpaper/aurora_light.jpg` | 24,781 B | 1280×960 | 4,915,200 B (4.69 MiB) | Yes (`app.slint:877`, 1 copy) |
| `engine/linux/assets/wallpaper/aurora_light_blur.jpg` | 22,626 B | 1280×960 | 4,915,200 B (4.69 MiB) | Yes (`theme.slint:67`, 1 copy) |
| `engine/linux/assets/wallpaper/aurora_dark.jpg` | 24,079 B | 1280×960 | 4,915,200 B (4.69 MiB) | No (0 hits) |
| `engine/linux/assets/wallpaper/aurora_dark_blur.jpg` | 21,722 B | 1280×960 | 4,915,200 B (4.69 MiB) | No (0 hits; `theme.slint:68` unused, stripped by Slint) |
| `engine/linux/assets/icons/paperfall-256.png` | 5,952 B | 256×256 | 262,144 B (256 KiB) | Yes (`app.slint:62`, 1 copy) |
| `engine/linux/assets/icons/paperfall.ico` | 13,476 B | multi | — | Yes (`.rsrc`, 14,848 B raw) |
| Other `engine/linux/assets/icons/*.png` (`32`/`64`/`128`/`512`) | 17,539 B | 32²–512² | 1,134,592 B sum | No (shipped in release zip) |
| `engine/linux/assets/*.svg` (3 files) | 10,537 B | vector | — | No (shipped in release zip) |
| `engine/assets/icons/*.svg` (224 Lucide icons) | 95,710 B | vector | — | Compiled only where used in `ui/icons.slint` |
| `engine/vendor/hayro-interpret/assets/*.pfb` (14 Foxit faces) | 264,741 B | — | — | Yes (1 copy each) |
| `engine/vendor/hayro-cmap/assets/cmaps.brotli` | 250,740 B | — | — | Yes (1 copy) |
| `engine/vendor/hayro-interpret/assets/CGATS001Compat-v2-micro.icc` | 8,464 B | — | — | Yes (1 copy) |
| `ATTRIBUTION.md` | 87,350 B | text | — | Yes (1 copy; both `include_str!` folded) |
| `engine/assets/models/*.rten` (2 OCR models) | 12,226,852 B (11.66 MiB) | — | — | **No** (loaded from disk by `pdfcraft-ocr`) |

Total `engine/linux/assets/` on disk: **251,596 B (245.7 KiB)**. Total verified fonts/images/CMaps/ICC/attribution in `.rdata`: **~8.69 MiB** (out of 32.64 MiB `.rdata`; the remaining ~23.9 MiB is lookup/Unicode/ICU/Slint item-tree/vtable/string data).

---

## 3. Startup, Idle & Frame-Time Measurements

### Startup Time to First Frame (3 clean runs, Dashboard)

| Run | Main Window Created/Visible | First Painted Non-Uniform Frame | First Slint FPS Console Log (+~1 s timer) |
|---|---:|---:|---:|
| Run 1 | 1,090 ms | 1,142 ms | 1,994 ms |
| Run 2 | 1,050 ms | 1,079 ms | 1,990 ms |
| Run 3 | 1,061 ms | 1,087 ms | 1,974 ms |
| **Median** | **1,061 ms** | **1,087 ms** | **1,990 ms** |

~1.05 s is spent in startup before the window appears (`EngineBridge::new()`, OpenGL/FemtoVG init, loading fonts/UI item tree, copying 87 KiB `ATTRIBUTION.md`, syncing initial models); only 26–52 ms elapses between window visibility and the first painted frame.

### Idle RAM & CPU (5 s window after launch, clean profile, `refresh_lazy`)

| Run | Working Set | Private Working Set | Private Commit | Peak WS | Idle CPU (20 threads) | Idle CPU (1 core eq.) |
|---|---:|---:|---:|---:|---:|---:|
| Run 1 | 196.88 MiB | 101.74 MiB | 130.56 MiB | 225.06 MiB | 0.016% (15.6 ms / 5004 ms) | 0.31% |
| Run 2 | 196.64 MiB | 101.49 MiB | 129.83 MiB | 225.25 MiB | 0.000% (0.0 ms / 5009 ms) | 0.00% |
| Run 3 | 196.29 MiB | 101.11 MiB | 129.69 MiB | 224.63 MiB | 0.016% (15.6 ms / 5013 ms) | 0.31% |

Idle Slint console output settled cleanly at `0 fps` (`[0 layers created]` on the initial paint). In an earlier probe run without profile isolation (where existing recents could lack thumbnails), idle output showed **11 fps** (`[0 layers created]`), consistent with the continuous `animation-tick()` skeleton pulse in `ui/dashboard.slint:153`.

### 50-Page PDF Scroll & Zoom Frame Times (`sample-50.pdf`, 1360×860 canvas)

Driven against the real top-level window using `PageDown` (scrolling page 1 → 50), continuous `WM_MOUSEWHEEL` (100 notches @ 40 ms), and `Ctrl+=` / `Ctrl+-` zooming (`100% → 400% → 100%`). Screenshots verified page `50 / 50` after scroll and `400%` during zoom.

| Workload | Mode | Observed FPS (1 s buckets) | Frame Time (`1000 / fps`) | Layers Created (`last frame`) |
|---|---|---:|---:|---|
| PageDown scroll (p. 1 → 50, ~13.2 s) | `refresh_lazy` | 58–60 (ramp 11/13 at start/end) | **16.7–17.2 ms** | **1–3 layers/frame** |
| PageDown scroll (p. 1 → 50, ~13.2 s) | `refresh_full_speed` | 58–60 | **16.7–17.2 ms** | **1–3 layers/frame** |
| Wheel scroll (100 notches @ 40 ms) | `refresh_lazy` | 59–60 (ramp 16/5 at start/end) | **16.7–16.9 ms** | **1 layer/frame** |
| Wheel scroll (100 notches @ 40 ms) | `refresh_full_speed` | 58–60 | **16.7–17.2 ms** | **1 layer/frame** |
| Zoom `100% → 400% → 100%` (`Ctrl+=`/`-`) | `refresh_lazy` | **3, 7, 10, 13, 13** (0 idle bucket) | **76.9–333.3 ms** | **0–2 layers/frame** |

Key observations:
- Steady scrolling hits the 60 Hz display / 16 ms `scroll_timer` ceiling on this i9-13900H, **but** FemtoVG reports **`[1..3 layers created]` on every active scroll frame** (driven by `drop-shadow-blur` on page slices and scrollbar thumbs).
- Rapid zooming to `400%` drops `refresh_lazy` throughput sharply (3–13 fps buckets, partly sparse between 250 ms key repeats + heavy 40 MiB page re-rasterization and model churn) and spikes Peak WS to **1,579.96 MiB** (see Memory section below).

---

## 4. Memory

### Private Working Set Across Required States (clean profile, `sample-50.pdf` + 4 mixed docs)

| State | Run(s) | Working Set | **Private Working Set** | Private Commit | Peak WS | Delta vs Start (PWS) |
|---|---|---:|---:|---:|---:|---:|
| **At start** (Dashboard idle, no docs) | 6 runs | 195.66–197.10 MiB | **100.54–101.96 MiB** (Bench10: **100.77 MiB**) | 128.05–132.35 MiB | 224.46–226.60 MiB | baseline |
| **50-page PDF** (initial, page 1 only) | 3 runs | 276.58–331.41 MiB | **175.71–199.62 MiB** | 204.66–230.92 MiB | 321.88–337.63 MiB | +75–99 MiB |
| **50-page PDF** (after scrolling all 50 pages at 100%) | 5 runs | 496.27–559.68 MiB | **394.43–425.02 MiB** (Bench10: **411.66 MiB**) | 427.60–460.36 MiB | 501.24–565.46 MiB | **+294–323 MiB** |
| **50-page PDF** (after zooming `100% → 400% → 100%`) | Bench4 | 1,244.78 MiB | **1,082.19 MiB** | 1,115.75 MiB | **1,579.96 MiB** | **+981 MiB** |
| **5 mixed docs open** (`pdf` scrolled + `docx` + `xlsx` + `pptx` + `md`) | 4 runs | 603.58–613.28 MiB | **457.71–467.40 MiB** (Bench10: **457.72 MiB**) | 489.00–501.60 MiB | 609.32–620.95 MiB | **+357–365 MiB** |
| **After closing all 5 tabs** (`+4 s`, Desk empty) | Bench10 | 349.90 MiB | **204.81 MiB** | 235.46 MiB | 619.41 MiB | **+104.04 MiB** |
| **After closing all 5 tabs** (`+8 s`, Desk empty) | Bench10 | 322.78 MiB | **177.68 MiB** | 208.31 MiB | 619.41 MiB | **+76.91 MiB** |

Why the numbers behave this way:
- At 100% zoom, `raster_scale_for_page(100, 612, 792) = 1.5` produces **918×1188×4 ≈ 4.36 MB** RGBA per page. All 50 pages ≈ **218 MB**, which fits completely inside `PageCache`'s 256 MiB budget — matching the ~+220 MiB jump from page 1 to page 50 scrolled (plus GL texture upload copies and text layers).
- At 400% zoom, `MAX_RASTER_DIM = 3600.0` produces **2781×3600×4 ≈ 40.0 MB** RGBA per page; rapid `Ctrl+=` steps queue visible + ±2 neighbor renders across multiple zoom buckets simultaneously, causing the **1.58 GiB Peak WS** spike before eviction drains.
- After closing all 5 tabs (verified `title = 'Paperfall'`, Desk showing all 5 recents with rendered thumbnails), **76.91 MiB PWS** remained retained at `+8 s` due to `state.thumbs` (never cleared), `deckcraft_fonts::FontDb::global()` permanently loaded on first `.pptx` open (~4.1 MiB raw + parsed font tables), OpenGL/FemtoVG texture/glyph-atlas pools, allocator retention, and `engine.release_memory()` never being called on tab close.

### How Each Cache Is Limited

| Cache | Location | Limit / Eviction | Gaps / Unbounded Parts |
|---|---|---|---|
| **Rendered pages (`PageCache`)** | `engine/linux/src/reader_viewport.rs:11-12, 162-306` | `CACHE_BUDGET_BYTES = 256 MiB`, LRU by `tick`, keyed by `(doc_id, page, bucket)`. `MAX_RASTER_DIM = 3600.0` caps single-page dimension (~40 MB RGBA max). Cleared per doc via `clear_doc(doc_id)`. | Active-doc pages in `keep_pages` are exempt from eviction (so high-zoom bursts can temporarily exceed 256 MiB). `stale_keys` is not pruned on LRU eviction. `page_texts` and `slide_notes` maps have **no byte/count cap** until `clear_doc`. `slint::Image` GL textures are held alongside CPU `SharedPixelBuffer`. |
| **Recent file thumbnails (`thumbs`)** | `engine/linux/src/main.rs:652, 955, 2759` | **None.** `HashMap<String, Image>` at `max_side = 320` (up to ~410 KiB RGBA each + GL texture). | Never evicted, never capped, never cleared even when tabs close or recents are removed. Grows monotonically for the process lifetime. |
| **Spreadsheet grids (`SheetViewState`)** | `engine/linux/src/main.rs:65-118, 396-426` | Viewport-windowed only: `visible_cells` cleared on window change or `SheetLoaded`, clamped to `vis_rows <= 80` × `vis_cols <= 48` (**≤3,840 cells**). `col_widths_px`/`col_offsets_px` capped at `512` cols. `find_hits`/`find_hit_set` capped at `500` (`worker.rs:688`). | Each background spreadsheet `OpenDocTab` clones and retains its full `sheet_view` (`visible_cells` + `find_hits`) until closed (`main.rs:1329`). |
| **Engine PDF idle renderers (`RendererCache`)** | `engine/mobile/src/lib.rs:446-450, 503-525` | `RENDERERS_PER_DOC = 3` idle `PageRenderer` instances per open PDF. Dropped on `close()` or `release_memory()`. | Not dropped per-pressure while multiple PDFs stay open; `engine.release_memory()` is only called at app shutdown (`main.rs:8493`), never on tab close (`main.rs:1389`). |
| **Engine text layers (`TextCache` / office `texts`)** | `engine/mobile/src/lib.rs:454-458, 553-570`; `word.rs:50`; `slides.rs:22` | One slot per page per open doc (`Vec<Option<Arc<PageText>>>`), cleared on `close()` or `release_memory()`. | **No page cap.** `worker.rs:641` extracts and caches `page_text` for **every** rendered page even if text selection/search is never used. |
| **DeckCraft `.pptx` undo stack & fonts** | `engine/linux/src/deck_session.rs:14-26, 36`; `worker.rs:342` | `MAX_UNDO_STEPS = 40` `Arc<Presentation>` snapshots per open `.pptx`. `worker.deck_map` cleared on tab close (`main.rs:1389`). | Opening a `.pptx` loads it **twice** (once via `engine.open()` in `worker.rs`, once via `DeckSession::open()` in `main.rs:2655`). `deckcraft_fonts::FontDb::global()` permanently keeps cloned bytes of all 13 `wordcraft_fonts::bundled()` faces for process lifetime. |

---

## 5. Top 10 Things That Make the UI Feel Less Than Fluid

| # | Issue | Location | Estimated Gain | Risk |
|---:|---|---|---|---|
| 1 | **Live `drop-shadow-blur` on every visible page slice, scrollbar thumb, card, and `GlassPanel`** — causes Slint/FemtoVG to allocate `[1..3 layers created]` every active scroll/zoom frame | `ui/viewer.slint:1001, 1237, 1467, 3018, 3143`; `ui/components.slint:51`; `ui/notes.slint:381-385` | **High** — removes per-frame offscreen layer churn; cuts GPU frame time ~2–5 ms on integrated GPUs & stops battery drain | **Low** — replace with pre-baked 9-slice/alpha-layered borders or disable blur while scrolling/animating |
| 2 | **Single worker thread (`paperfall-worker`) serializes all heavy jobs** (open, page render, thumbnail, search, save, backdrop blur) — scrolling waits behind thumbnails, search, or previous renders | `engine/linux/src/worker.rs:344-727` | **High** — 2–4× faster page pop-in during fast scroll/zoom and prevents stalls when opening files/searching | **Medium** — requires priority queue + cancellation & thread-safety review of `EngineBridge` |
| 3 | **Rapid zoom bursts render stale/prefetched 40 MiB pages across multiple buckets** (no mid-render cancel, ±2 prefetch during zoom animation, huge `in_flight` overlap) | `reader_viewport.rs:11-12, 260-306`; `main.rs:2365-2405, 5258-5345` | **High** — cuts zoom peak RAM from **1.58 GiB → ~400–550 MiB** and eliminates 3–13 fps stalls during rapid `Ctrl+=`/`-` | **Medium** — debounce prefetch until zoom settles; drop prefetch for high zoom buckets (>200%) |
| 4 | **`worker.rs` extracts `page_text()` synchronously on every `RenderPage`** — extra CPU work + unbounded `TextCache` growth during pure scrolling | `engine/linux/src/worker.rs:638-643` | **Medium–High** — trims per-page render latency (especially text-heavy PDFs) and shrinks PDF RAM | **Low** — lazy-fetch `page_text` only when selection, copy, or search needs it |
| 5 | **Fixed 16 ms `TimerMode::Repeated` scroll & zoom loops** (`scroll_timer`, `zoom_anim_timer`) — not vsync-locked, causing beat/judder on 60/90/120/144 Hz panels | `engine/linux/src/main.rs:4975, 5314` | **Medium** — visibly smoother scroll/zoom pacing, especially on high-refresh displays | **Medium** — switch to Slint animation tick / window redraw hook |
| 6 | **Per-frame `VecModel` churn in `sync_visible_slices()`** — every zoom tick rebuilds `PageSliceData` + 3 nested `VecModel`s (`highlights`, `selections`, `pending_markups`) per visible page | `engine/linux/src/main.rs:2220-2321` | **Medium** — removes heap allocations and Slint binding invalidation during continuous zoom | **Low** — apply transform/scale in Slint or reuse nested models when empty/unchanged |
| 7 | **Continuous `animation-tick()` skeleton pulse redraws** whenever any page or recent thumbnail is missing (measured **11 fps at idle** on un-isolated profile) | `ui/app.slint:1570`; `ui/dashboard.slint:153`; `ui/viewer.slint:912` | **Medium** — eliminates idle GPU/CPU wakeups and flicker when a thumbnail fails permanently | **Low** — stop pulsing on failed thumbnails or gate pulse with a capped timeout / static shimmer |
| 8 | **Synchronous UI-thread calls: `sheet_cells_range()`, `take_snapshot()`, and duplicate `DeckSession::open()`** — blocks the event loop during sheet scroll, modal open, and `.pptx` open | `engine/linux/src/main.rs:418-420, 2655, 8512` | **Medium** — eliminates input hitches on large Excel sheets, modal open, and heavy decks | **Medium** — move `DeckSession::open` and sheet window loads to worker; cache/downsample modal backdrop |
| 9 | **`blur_rgba_downsampled()` uses an O(w·h·r) nested loop** instead of a sliding-window box blur | `engine/linux/src/worker.rs:933-996` | **Low–Medium** — ~5–10× faster modal backdrop blur (frees the worker thread sooner) | **Low** — straightforward algorithmic swap with identical visual result |
| 10 | **`sync_dashboard()` rebuilds the entire `recents` `VecModel` on every `ThumbnailReady`** — up to 12–40 full list rebuilds back-to-back on launch | `engine/linux/src/main.rs:939-973, 2758-2760` | **Low** — removes startup micro-stutters and redundant image clones | **Low** — update only the matching row via `set_row_data` |

*(Also worth noting from the codebase: `sync_visible_slices()` rebuilds the full `VecModel` on non-Windows platforms, and `GlassPanel` binds `source-clip-*` to `self.absolute-position` every frame for every glass panel.)*

---

## 6. Top 10 Binary & Asset Size Savings

| # | Saving | Location | Estimated Gain | Risk |
|---:|---|---|---|---|
| 1 | **Enable size-focused release profile** (`opt-level = "s"` or `"z"`, `lto = "fat"`, `panic = "abort"`) — current binary is 72.1% `.text` (92.5 MiB) + 2.77 MiB `.pdata` | `engine/Cargo.toml` (`[profile.release]`) | **25–45 MiB** (~20–35% of `.exe`, ~2.5 MiB from `.pdata` + huge `.text` drop) | **Low–Medium** — verify unwind/panic handling (`catch_unwind` in dependencies) and benchmark raster speed |
| 2 | **Make `pdfcraft-js` (`boa_*` + `regress`) optional via Cargo feature** — full JS engine is linked even though Paperfall UI exposes no scripting | `engine/crates/engine/Cargo.toml` | **~5.9 MiB `.text` + significant `.rdata`** (total ~7–10 MiB) | **Low** — interactive PDF JS forms won't run if disabled |
| 3 | **Deduplicate embedded TTF fonts across Slint, `wordcraft-fonts`, `pdfcraft-fonts`, and `gridcraft-pdf`** — verified byte-for-byte duplicate copies in `.rdata` | `ui/app.slint:4-7`; `crates/fonts/src/craft.rs:163-165`; `vendor/gridcraft-pdf/src/embed.rs:26-28`; `vendor/wordcraft-fonts/src/fontdb/face.rs:17-29` | **3.36 MiB exact `.rdata`** (3,525,476 B verified) | **Low** — expose shared `&'static [u8]` slice from one crate and load into Slint via memory font API / single source |
| 4 | **Make `pdfcraft-ocr` (`rten*` + `ocrs`) optional via Cargo feature** — OCR runtime is compiled in even though Paperfall ships no `.rten` models and has no OCR UI | `engine/crates/engine/Cargo.toml` | **~2.8 MiB `.text`** (plus `.rdata` ML op tables) | **Low** — zero UI impact until OCR UI + models are added |
| 5 | **Feature-gate unused `pdfcraft-*` modules** (`xfa`, `a11y`, `preflight`, `redact`, `sign`, `optimize`, `compare`, `print`, `audit`) | `engine/crates/engine/Cargo.toml` | **~2.4 MiB `.text`** | **Medium** — requires refactoring `pdfcraft-engine` command/tool registry behind features |
| 6 | **Trim `image` / codec surface** (`image_webp` 1.5 MiB, `zune_jpeg` 1.2 MiB, `tiff` 722 KiB, `moxcms` 453 KiB, `ratex_*` 768 KiB) | `engine/crates/engine/Cargo.toml`, `engine/mobile/Cargo.toml` | **~2.0–4.0 MiB `.text`** (depending on which formats/math rendering stay enabled) | **Medium** — must verify PDF/Office embedded image & math decoding stays intact |
| 7 | **Subset or drop unused bundled font weights/families** (e.g., `SourceSerif4` 5 faces = 1.13 MiB, `SourceSans3-Semibold` 416 KiB, `DancingScript` 130 KiB, full glyph coverage) | `engine/assets/fonts/`, `wordcraft-fonts` | **~1.5–2.5 MiB `.rdata`** (plus ~4 MiB less runtime `FontDb` RAM) | **Medium** — fallback fidelity for `.docx`/`.pptx` on machines lacking Office fonts |
| 8 | **Compress or lazy-load `wordcraft-fonts` / remove unused `lightcraft`/`uniffi` linkage** — `artefact-mobile` pulls `uniffi` and `lightcraft-*` for Android even on desktop | `engine/mobile/Cargo.toml`, `engine/linux/Cargo.toml` | **~0.5–1.5 MiB** (`.text` + `.rdata`, plus faster compile times) | **Low–Medium** — gate `uniffi` / `lightcraft` behind Cargo features for desktop |
| 9 | **Split/compress `krilla` / `wordcraft_pdf` / `deckcraft_pdf` export crates** — PDF export engines linked unconditionally (e.g., `krilla` 619.7 KiB, `wordcraft_pdf` 201.2 KiB) | `engine/mobile/Cargo.toml`, `engine/linux/Cargo.toml` | **~0.8–1.2 MiB `.text`** (if export-to-PDF moved behind feature) | **Low–Medium** — would remove Office/Slides → PDF export if turned off |
| 10 | **Remove unused wallpaper/icon files from repo/zip & lazy-load `ATTRIBUTION.md`** (`aurora_dark*.jpg` 45.8 KiB unused on disk; `ATTRIBUTION.md` 87.3 KiB copied eagerly at startup into UI property `main.rs:3085`) | `engine/linux/assets/wallpaper/`; `engine/linux/src/main.rs:3085, 8854` | **~85–130 KiB** (or ~85 KiB startup alloc + cleaner assets if shipped as text file instead of `include_str!`) | **Low** — load `ATTRIBUTION.md` only when Settings → Attribution opens |
