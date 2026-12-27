# Paperfall — Manual Testing Checklist

Headless UI smoke tests and engine format tests cover pages, modals, callbacks,
stale backdrop handling, and opening `.pdf`, `.docx`, `.xlsx`, `.pptx`, `.md`,
`.txt`, and `.csv` files. Check the items below manually on a real Wayland
session before releasing:

## Gestures & Windowing
- [ ] **Pinch zoom:** Two-finger trackpad pinch zooms smoothly around the cursor in PDF/DOCX/PPTX; cancelling a gesture restores the previous zoom level.
- [ ] **Fullscreen (`F11`):** Sidebar/header hide cleanly, reader stays usable, and `F11` or `Esc` restores the normal window frame.
- [ ] **Window resize & glass:** Resizing the window keeps `GlassPanel` source-clipped frosted blur aligned with the aurora wallpaper with no stretched edges.

## Document Interaction
- [ ] **Drag select & markup:** Click-drag selects text accurately on PDF, Word, and PPTX pages; applying Highlight (all 6 pastel colors), Underline, and Strikethrough aligns with the selected text.
- [ ] **Spreadsheet editing & scrollbars:** Double-clicking or typing edits cells inline, Undo/Redo buttons reflect `can-undo`/`can-redo`, Fill/Text Color popovers align under their buttons and dismiss on outside click.
- [ ] **Presentation mode (`F5`):** Slides fill the viewport, arrow keys / Space advance and go back, `B` / `.` blanks the screen, and `Esc` exits back to normal reading.

## Visual & Platform Checks
- [ ] **Aurora wallpapers & glass:** Light theme shows pale sky with soft lavender/pink glows (no deep indigo); Dark theme shows navy with faint teal/violet glows (no neon).
- [ ] **Modal blurred backdrop:** Opening Shortcuts, Task, Checklist, Note, Sticky, Organize Pages, Split, Signature, Forms, or Password modal shows a blurred snapshot of the *current page* with a light tint on top (not raw aurora). Closing with `Save`, `Cancel`, `×`, or `Esc` never crashes or flashes a stale frame.
- [ ] **Clean Flat Appearance toggle:** Switching it on in Settings disables aurora wallpaper, source-clip blur, modal snapshot blur, and thumbnail skeleton pulses; switching it off restores glass immediately.
- [ ] **Outfit display font:** Headings on Desk, Notes, Tools, and Settings render cleanly with proper weight and contrast.
- [ ] **XDG desktop portals:** Open File, Pin Workspace, Save As, and Export open native system dialogs and handle Cancel gracefully.
- [ ] **Crash log:** If an unexpected panic ever occurs, confirm details and backtrace are appended to `~/.local/share/paperfall/crash.log`.

## Settings Visual Checklist (Light & Dark)
Check every section in **both** Light and Dark themes (plus Clean Flat Appearance on/off):
- [ ] **Two-panel layout:** Left `SECTIONS` rail (`Appearance`, `Reading`, `Editing`, `Files`, `Shortcuts`, `About`) and right detail pane both fill the height cleanly with no collapsed empty bars or binding-loop glitches.
- [ ] **Monochrome icons:** All section nav icons and row icon badges are monochrome tinted with the accent blue — no rainbow icon tiles.
- [ ] **Appearance:** `Theme` (System/Light/Dark), `Clean Flat Appearance`, `Glass Intensity` (Off/Light/Full), `Reduce Motion`, `Interface Size` (90%/100%/115%/125%), `System Font`, and `Toolbar Labels` are all legible, aligned, and persist across restart in `~/.config/paperfall/settings.json`.
- [ ] **Reading:** `Default Zoom` (75%/100%/125%/150%), `Remember Last Page`, and `Invert PDF Pages at Night` display cleanly and reopen docs at the saved page when enabled.
- [ ] **Editing:** `Default Highlight Colour` shows all 6 pastel swatches; `Confirm Before Closing Unsaved Documents` prompts before discarding unsaved edits.
- [ ] **Files:** `Recent Files Limit` (10/20/40/80), `Clear recents`, `Open Data Folder`, and `Export` / `Import` backup buttons work cleanly.
- [ ] **Shortcuts:** Displays the compact inline shortcut rows and `Open Full Reference` opens the modal overlay.
- [ ] **About & Licenses:** Shows `Paperfall <version>`, `MIT OR Apache-2.0 · Built with Slint (GPLv3)`, unofficial port disclaimer, upstream & engine credits, `Engine Version`, config/data paths, and **no** `"181 automation tools"` text. `Copy diagnostics` copies info to clipboard; `Licenses` renders `ATTRIBUTION.md` and returns via `Back to About`.

## Dark Sticky Notes & Spreadsheet Tab Bar
- [ ] **Dark sticky notes:** Butter, Peach, Sage, Sky, Lavender, Blush, and Orchid cards appear as muted, low-saturation tinted slate-pastels with crisp readable text (no neon gold/crimson/blue/violet).
- [ ] **Spreadsheet bottom bar:** Horizontal green pill scrollbar sits in its own strip below the grid cells, and the sheet tab bar sits in its own row strictly below that — neither overlaps cells or each other.

## Tools Launcher Checklist
- [ ] **Mixed-size bento tiles:** `Merge PDFs`, `Split PDF`, `Images to PDF`, `Export Office to PDF`, `Protect PDF`, `Unlock PDF`, and `Rotate / Extract` look crisp in Light, Dark, and Clean Flat modes (`Desk Notes`, `Checklists`, and `Pin Workspace` are removed).
- [ ] **Portal workflow:** Clicking each tile opens the options dialog + native portal file picker, displays progress while running on the worker thread, prompts for output file/folder, and shows the toast with a working **Open result** button.
