# Artefact Linux (`engine/linux`) Read-Only Audit

Snapshot taken before editing Settings Default Zoom. No tests or clippy were run.
Total source size: **26,391 lines** across 19 files (`src/*.rs` + `ui/*.slint`).

---

## 1. Crash / Panic & UI-Freeze Risks

Good baseline: **0** `.unwrap()`, `.expect()`, `panic!()`, `todo!()`, or `unimplemented!()` calls exist in non-test code under `engine/linux/src/`.

| Severity | Issue | Location |
|---|---|---|
| **High** | **Blocking D-Bus / `gsettings` subprocesses on the UI thread.** `detect_system_dark()` spawns `gdbus` and up to two `gsettings` commands with `.output()` synchronously. Invoked via `resolve_dark(ThemeChoice::System)` at startup and inside `on_theme_changed`. A stalled desktop portal freezes the entire window until timeout. | `src/main.rs:894`, `src/main.rs:900`, `src/main.rs:926`, `src/main.rs:940`, `src/main.rs:3968` |
| **High** | **250 `RefCell::borrow_mut()` calls with 0 `try_borrow*()` guards.** Any Slint property setter triggered while a mutable borrow is held that re-enters another callback will panic at runtime (`BorrowMutError`). Scope borrows tightly or switch hot paths to `try_borrow_mut()`. | `src/main.rs` (lines 1–8990; e.g., `2740`, `2913`, `3600`, `3692`, `8839`–`8917`) |
| **Medium** | **Synchronous spreadsheet engine calls on the UI thread.** Column resize/autofit (scans up to 300 rows via `sheet_cells_range`), clear contents, and formatting invoke `eng.sheet_command` directly on the UI thread, risking stalls on large `.xlsx` workbooks. | `src/main.rs:8441`, `src/main.rs:8495`, `src/main.rs:8504`, `src/main.rs:8654`, `src/main.rs:8692`, `src/main.rs:8757` |
| **Medium** | **Synchronous `std::fs` I/O on the UI thread.** Settings import/export (`std::fs::read`/`write`), **63** `save_settings`/`save_library`/`load_*` calls, and `std::fs::canonicalize()` on open/drop/startup can stall on slow disks or hung FUSE/NFS/gvfs mounts. | `src/main.rs:1687`–`1689`, `src/main.rs:2917`, `src/main.rs:3377`, `src/main.rs:3384`, `src/main.rs:3660`, `src/main.rs:8794` |
| **Low** | **Direct `Vec` indexing on column widths.** Currently guarded by `if c >= s.sheet_view.col_widths_px.len()` at line 8470, but fragile if refactored; prefer `get_mut(c)`. | `src/main.rs:8470`, `src/main.rs:8501` |
| **Low** | **Unawaited `xdg-open` spawns** ignore errors (`let _ = ...`) or spawn directly from UI callbacks without checking status/fallback notification on the toast open-result path. | `src/main.rs:4216`, `src/main.rs:4333` |

---

## 2. Hard-Coded Colours, Fonts, and Sizes Outside `theme.slint`

`font-family` is cleanly centralized (**0** literal `font-family: "..."` strings outside `theme.slint`). However, hex colours and literal `font-size` values are heavily scattered:

| File | Hex Colours | Literal `font-size` | Severity | Notable Lines |
|---|---:|---:|---|---|
| `ui/viewer.slint` | 214 | 60 | **High** | Scrollbars (`3110`–`3133`), Fill/Text/Properties popovers (`3230`–`3310`), ink/text color swatches (`1962`–`1966`, `2180`–`2184`), fill underline (`2361`), search hits (`992`) |
| `ui/notes.slint` | 119 | 25 | **High** | `WorkspacePalette` hex tables duplicated outside `theme.slint` (`113`–`178`) |
| `ui/app.slint` | 108 | 90 | **High** | Inline modal chrome, presenter laser dot (`3898`), drop-slot and badge literals; no shared type scale |
| `ui/components.slint` | 38 | 7 | **Medium** | Glass sheen/shadow tints (`54`–`130`), `CandyPill` text contrast (`197`, `206`, `274`), `ToggleSwitch` (`287`–`299`), `SwatchDot` border (`413`) |
| `ui/dashboard.slint` | 22 | 13 | **Medium** | Card borders/shadows and 11–24px literal font sizes |
| `ui/sidebar.slint` | 16 | 8 | **Low** | Active/hover surface literals and row font sizes |
| `ui/settings.slint` | 3 | 18 | **Low** | Surface literals (`16`, `125`) — font sizes already multiply by `Theme.ui-scale`, whereas most other views do **not** apply `Theme.ui-scale` |
| `ui/icons.slint` | 1 | 0 | **Low** | Default icon tint `#172033` (`88`) |

Note: Only `ui/settings.slint` consistently scales `font-size` by `Theme.ui-scale`, so changing **Interface Size** does not uniformly scale `viewer.slint`, `dashboard.slint`, `notes.slint`, `sidebar.slint`, or `app.slint`.

---

## 3. Inconsistent UI Patterns Across Pages and Dialogs

| Severity | Issue | Location |
|---|---|---|
| **High** | **Inconsistent Interface Size scaling (`Theme.ui-scale`).** Applied throughout `settings.slint`, largely absent across `app.slint`, `viewer.slint`, `dashboard.slint`, `notes.slint`, and `sidebar.slint`. | `ui/settings.slint:38`–`734` vs other `.slint` files |
| **Medium** | **Mixed modal sizing strategies.** Tool modal fits `tool-modal-body.preferred-height`, Shortcuts modal uses fixed `height: 490px`, Confirm Close uses fixed `height: 196px` with a `vertical-stretch: 1` spacer, and Notes/Task modals live separately in `notes.slint` with their own padding/footer layout. | `ui/app.slint:1232`, `ui/app.slint:3113`, `ui/app.slint:3486`–`3539`, `ui/notes.slint:713`, `ui/notes.slint:943` |
| **Medium** | **Spreadsheet popovers bypass `GlassPanel`.** Fill (`open-menu == 10`), Text Color (`open-menu == 11`), and Doc Properties popovers hand-roll dark/light `#1B2133F8` / `#FFFFFFFC` backgrounds and drop shadows instead of reusing `GlassPanel`. | `ui/viewer.slint:3230`–`3310` |
| **Low** | **Hard-coded ink/text swatch rows** in annotation ink and PDF add-text popovers are not exported from `theme.slint` like `HighlightPalette`. | `ui/viewer.slint:1962`–`1966`, `ui/viewer.slint:2180`–`2184` |
| **Low** | **Different scrollbars** — emerald frosted pill in spreadsheet vs frosted-white pill in reader vs default `Flickable` in Settings/Desk/Notes. | `ui/viewer.slint:3110`–`3133` |

---

## 4. Dead Code and Duplicated Logic

### Dead Code (from compiler `dead_code` warnings, **Low** severity)
- `src/deck_session.rs:70`, `362`, `371`, `378` — `slide_count`, `save`, `export_pdf`, `slide_title` unused.
- `src/engine_bridge.rs:131`, `753`, `887`, `891`, `977` — `word_at`, `set_metadata`, `word_paragraph_at`, `word_caret`, `parse_markdown` unused.
- `src/engine_bridge.rs:1138`, `1144` — `AddedTextItem::font` unread, `SimpleMdBlock` never constructed.
- `src/models.rs:138`, `147`, `219`, `241` — `CheckItem::new`/`toggle`, `Note::new_list`/`archive_completed` unused.
- `src/render_util.rs:167` — `rgb_hex` unused.
- `src/storage.rs:19` — `AppPaths::cache_dir` unread.
- `src/worker.rs:44`, `112`, `194`, `201`, `208`, `252`, `280`, `285`, `290`, `296` — `ToolKind::id`, `WorkerJob::RunExport`, and unread fields on `WorkerEvent` variants.

### Duplicated Logic
| Severity | Duplication | Location |
|---|---|---|
| **Medium** | **File-kind badge colour mapping duplicated in 3 `.slint` files** (including `"XLSX" \| "XLSB" \| "XLS" \| "ODS" \| "CSV" \| "TSV"`). Extract a pure helper onto `Candy` or `Theme`. | `ui/components.slint:258`, `ui/dashboard.slint:171`, `ui/sidebar.slint:58` |
| **Medium** | **`std::fs::canonicalize(&folder).unwrap_or(folder)` repeated 7 times** in `portal.rs`. Extract a small helper function. | `src/portal.rs:79`, `114`, `148`, `175`, `212`, `246`, `303`, `348` |
| **Medium** | **Underline / strikeout quad calculation duplicated** between PPTX and PDF/Word markup handlers. | `src/main.rs:7023`–`7026`, `src/main.rs:7074`–`7077` |
| **Low** | **`tool_meta` strings** mirror tile titles/subtitles in `ui/dashboard.slint`. Single-source via Rust or a Slint global. | `src/main.rs:1003`–`1015`, `ui/dashboard.slint:560`–`650` |
| **Low** | **Spreadsheet popover chrome** repeated verbatim for Fill, Text Color, and Properties. | `ui/viewer.slint:3230`, `3270`, `3306` |

---

## 5. Oversized Files & Suggested Split Plan

| File | Lines | Severity | Suggested Split |
|---|---:|---|---|
| `src/main.rs` | 10,182 | **High** | Split into: `state.rs` (`AppState`, `SheetView`, snapshot save/restore), `sheet_controller.rs` (lines 137–675, 8149–8780), `doc_viewer.rs` (lines 2223–2620, 6855–8145), `notes_controller.rs` (lines 1142–1486 + note/task callbacks), `tools_controller.rs` (`tool_meta` + tool callbacks), `worker_events.rs` (`handle_worker_event`), `theme_detect.rs` (`resolve_dark` + async `detect_system_dark`), `tests/` integration/smoke modules (lines ~9000–10182). Keep `main.rs` < 400 lines as wiring only. |
| `ui/app.slint` | 3,918 | **High** | Extract `ui/modals.slint` (Shortcuts, Page Manager, Tool options, Confirm Close, Note/Task wrappers) and `ui/presenter.slint` (fullscreen PPTX stage & laser dot at lines 3740–3918). |
| `ui/viewer.slint` | 3,354 | **High** | Extract `ui/sheet_viewer.slint` (virtualized grid, formula bar, emerald pill scrollbars, Fill/Text popovers) and `ui/viewer_popovers.slint` (Highlight swatches, Pages dropdown, Ink/Text tool popovers, Doc Properties). |
| `src/worker.rs` | 1,263 | **Medium** | Split tool jobs into `src/worker_tools.rs` and export/save helpers into `src/worker_io.rs`. |
| `ui/notes.slint` | 1,230 | **Medium** | Move `WorkspacePalette` tokens into `theme.slint` and extract editor modals into `ui/note_modals.slint`. |
| `src/engine_bridge.rs` | 1,158 | **Medium** | Split into `bridge_pdf.rs`, `bridge_office.rs`, and `bridge_tools.rs` behind `EngineBridge`. |

---

## 6. Features Advertised in `README.md` That Aren't Fully Working / Out of Date

| Severity | README Claim | Actual Status | Location |
|---|---|---|---|
| **Medium** | `"Word and rich text (.docx, .odt, .rtf, .md, .txt): view and mark up text, undo/redo, save back to the original format."` | Saving routes `DocumentKind::Word` through `engine.save_office(doc_id, path)` — verify `.md` and `.txt` round-trip fidelity (WordCraft may save OOXML/RTF or refuse plain Markdown markup persistence). | `README.md:13`, `src/worker.rs:1020` |
| **Medium** | `"Desk: recent documents, notes, checklists and sticky notes with Markdown preview."` | `parse_markdown` in `engine_bridge.rs:977` is **dead code** (`never used`); no live Markdown preview toggle/renderer was found in `ui/notes.slint`. | `README.md:16`, `src/engine_bridge.rs:977` |
| **Low** | `Roadmap: - [ ] PDF tools: merge, split, compress, create from images` | **Out of date:** Merge, Split, Images to PDF, Export Office to PDF, Protect, Unlock, and Rotate/Extract are **already implemented** on the Tools page; only **Compress** is missing. | `README.md:23`, `ui/dashboard.slint:556`–`650` |
| **Low** | `"PowerPoint (.pptx): slide strip, speaker notes, slide reordering, fullscreen presentation mode with laser pointer."` | Speaker notes bar is read-only display (`viewer.slint:2279`), not editable; laser pointer and slide reordering are implemented (`app.slint:3744`–`3899`). | `README.md:15`, `ui/viewer.slint:2279` |
| **Low** | `"the highlight colour palette in the vendored engine/vendor/wordcraft-engine was changed to softer pastel shades."` | True that `engine/vendor/wordcraft-engine` exists; note `engine/linux` also defines its own `HighlightPalette` (`theme.slint`) and maps Word highlights via OOXML names (`yellow`, `brightGreen`, `turquoise`, `pink`, `darkYellow`, `violet`). | `README.md:48`, `src/main.rs:2263` |
