# Project Rules & UI Standards (`artefact-linux`)

## 1. Architecture & Scope
- Keep all desktop UI and integration changes modular inside `engine/linux/` without modifying upstream core crates (`engine/mobile`, `PdfCraft`, `WordCraft`, `DeckCraft`, `GridCraft`, `LightCraft`).
- Use **Fish shell** syntax for any terminal instructions.
- Keep heavy work (PDF rendering, merge, text extraction, file I/O) on the background worker thread (`engine/linux/src/worker.rs`)—never block the Slint UI thread.
- Keep RAM bounded: evict full-resolution page bitmaps when closing documents or switching inactive tabs.

## 2. Strict UI & Layout Discipline (Slint 1.19)
- **No Stretched Dropdowns or Popovers:** Every dropdown menu and popover must size tightly to its content (`preferred-height` + comfortable padding)—never leave empty vertical whitespace below menu items.
- **No Redundant Bars or Duplicate Buttons:** Never duplicate buttons across headers and grids, and never add full-width floating bars that obscure the document.
- **Crisp Aesthetic Palette & Scoped Muted Tones:** UI buttons, badges, and chips use crisp aesthetic colors (`Candy` tokens, soft green Save buttons, soft coral-pink `#FF5B4F` / `#F87171` close/delete icons). Document highlighters use translucent pastel shades. **Only spreadsheet alphabet/text colors** use calm, muted contrast / dusty-ink tones (never harsh primary neons or invisible pale pastels).
- **Universal Checkmarks & Visible Actions:** Use crisp `✓` checkmarks everywhere instead of empty round radio circles. Keep delete (`🗑`) icons on recent document cards and close/remove (`×`) icons on sidebar open docs and workspaces clearly visible (soft coral-pink `#F87171`, deepening to `#FF5B4F` on hover) without flickering.
- **Document Properties (`i`):** Keep `i` strictly for read-only metadata beside the document filename—never bury file actions (`Save As`, exports) inside `i`.

## 3. Quality, Safety & Verification
- **Zero Unhandled Panics:** Guard against empty text selections, missing file paths, and out-of-bounds page indices—surface friendly toast messages instead of crashing.
- After modifying `.rs` or `.slint` files, always verify compilation with `cd engine && cargo check -p artefact-linux`.
- After completing major multi-file feature or UI changes, run `coderabbit review --agent` (without `--use-credits` unless explicitly asked) and fix any critical or major bugs before finishing.
