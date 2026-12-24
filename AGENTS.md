# Project Rules & UI Standards (`artefact-linux`)

## 1. Architecture & Scope
- Keep all desktop UI and integration changes modular inside `engine/linux/` without modifying upstream core crates (`engine/mobile`, `PdfCraft`, `WordCraft`, `DeckCraft`, `GridCraft`, `LightCraft`).
- Use **Fish shell** syntax for any terminal instructions.
- Keep heavy work (PDF rendering, merge, text extraction, file I/O) on the background worker thread (`engine/linux/src/worker.rs`)—never block the Slint UI thread.
- Keep RAM bounded: evict full-resolution page bitmaps when closing documents or switching inactive tabs.

## 2. Strict UI & Layout Discipline (Slint 1.19)
- **No Stretched Dropdowns or Popovers:** Every dropdown menu and popover must size tightly to its content (`preferred-height` + comfortable padding)—never leave empty vertical whitespace below menu items.
- **No Redundant Bars or Duplicate Buttons:** Never duplicate buttons across headers and grids, and never add full-width floating bars that obscure the document.
- **Calm, Human-Crafted Visuals:** Avoid loud neon/yellow highlights, generic top accent bars, or rainbow-colored elements. Keep surfaces calm and cohesive across Light and Dark themes.
- **Universal Checkmarks & Hover Deletes:** Use crisp `✓` checkmarks everywhere instead of empty round radio circles. Keep delete (`🗑`) icons hidden or understated until row/card hover (turning red on hover) without flickering.
- **Document Properties (`i`):** Keep `i` strictly for read-only metadata beside the document filename—never bury file actions (`Save As`, exports) inside `i`.

## 3. Quality, Safety & Verification
- **Zero Unhandled Panics:** Guard against empty text selections, missing file paths, and out-of-bounds page indices—surface friendly toast messages instead of crashing.
- After modifying `.rs` or `.slint` files, always verify compilation with `cd engine && cargo check -p artefact-linux`.
- After completing major multi-file feature or UI changes, run `coderabbit review --agent` (without `--use-credits` unless explicitly asked) and fix any critical or major bugs before finishing.
