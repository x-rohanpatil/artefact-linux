# Artefact Linux — Manual Testing Checklist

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
- [ ] **Crash log:** If an unexpected panic ever occurs, confirm details and backtrace are appended to `~/.local/share/artefact/crash.log`.
