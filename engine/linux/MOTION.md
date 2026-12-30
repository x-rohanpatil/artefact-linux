# Paperfall Desktop Motion Spec

All durations, delays, distances, and scale deltas multiply by `Theme.motion-scale` (`reduce-motion ? 0.0 : Math.max(0.0, motion-intensity)` in [`ui/theme.slint`](ui/theme.slint)). Zero timers drive animation frames; every transition is an interruptible Slint property animation and never loops.

Easing tokens:
- `ease-out-expo`: `cubic-bezier(0.16, 1.0, 0.3, 1.0)`
- `spring-ish`: `cubic-bezier(0.34, 1.56, 0.64, 1.0)`
- `in-out`: `cubic-bezier(0.65, 0.0, 0.35, 1.0)`

## Motion Recipes

| Recipe | Duration | Easing token | Distance / Transform |
| --- | --- | --- | --- |
| `enter` | `280–320 ms` (popovers `200 ms`, toast `300 ms`, cross-fade `160 ms`) | `ease-out-expo` (`spring-ish` for modal scale/y) | opacity `0 → 1`; views `+24 px → 0` (x); modals `+16 px → 0` (y), scale `0.94 → 1`; cards/toast `+24 px → 0` (y); popovers `±8 px → 0` (y) |
| `exit` | `140–200 ms` (views/popovers `140 ms`, modals `180 ms`, toast/tab close `200 ms`) | `in-out` (`ease-out-expo` for tab close) | opacity `1 → 0`; views `0 → -12 px` (x); modals `0 → +16 px` (y), scale `1 → 0.94`; toast `0 → +24 px` (y); tab width `w → 0` |
| `hover` | `180 ms` | `ease-out-expo` | cards/tiles/chips lift `-4 px` (y); buttons/rows fade background/border/tint |
| `press` | `90 ms` down / `260 ms` release | `ease-out-expo` down / `spring-ish` release | scale `1 → 0.97 → 1` (toggle thumb `1 → 0.90 → 1`, `220 ms` release) |
| `glide` | `220–320 ms` (tabs `240 ms`, sidebar pill `280 ms`, toggle `220 ms`, collapse `320 ms`) | `ease-out-expo` (`spring-ish` for toggle thumb) | position/size interpolation (`x`, `y`, `width`, `height`, `border-radius`) |
| `emphasis` | `180 ms` (label fade `120 ms`) | `ease-out-expo` (`in-out` for fades) | border/tint/opacity focus state, active swatch ring, indicator fade |

## Screen & Interactive Element Audit

Elements marked **none** below had no animation prior to Step 4 of this polish pass.

| Screen / Area | Element | Current motion | Target recipe | Status before Step 4 |
| --- | --- | --- | --- | --- |
| Global Shell | Sidebar collapse rail (`width`) | `width` 320 ms `ease-out-expo`; labels fade out 120 ms first | `glide` + `exit` | animated |
| Global Shell | Sidebar nav rows (`NavItem`, `OpenDocItem`, `WorkspaceItem`) | single gliding pill (`y` 280 ms `ease-out-expo`), hover bg 180 ms, press `0.97` / spring release | `glide` + `hover` + `press` | animated |
| Global Shell | Sidebar Open File & P-expand button | hover bg 180 ms, press `0.97` / spring release, icon slides on collapse | `hover` + `press` + `glide` | animated |
| Global Shell | Sidebar close/remove (`×`) buttons | opacity 120 ms, hover bg 180 ms, press `0.97` / spring release | `emphasis` + `hover` + `press` | animated |
| Global Shell | View switches (Desk, Viewer, Notes, Tools, Settings) | out `-12 px` left + fade 140 ms; in `+24 px` right + fade 320 ms `ease-out-expo` | `exit` + `enter` | animated |
| Global Shell | Shared modal backdrop & drag overlay scrim | opacity 200 ms in / 180 ms out `in-out` | `enter` + `exit` | animated |
| Global Shell | Modals (Shortcuts, Page Manager, Split, Signature, Forms, Task, Sticky, Tool, Confirm, Password, Drop) | scale `0.94 ↔ 1`, `y` `16 px ↔ 0` (`spring-ish` 280 ms in / `in-out` 180 ms out), opacity | `enter` + `exit` | animated |
| Global Shell | Toast pill & `"Open result"` button | `y` `+24 px` + fade 300 ms in / 200 ms out; button hover bg 180 ms + press `0.97` | `enter` + `exit` + `hover` + `press` | animated |
| Global Controls | `IconBtn`, `CandyPill`, `SwatchDot` | hover bg/border 180 ms, press `0.97` (90 ms down, 260 ms `spring-ish` release) | `hover` + `press` | animated |
| Global Controls | `DeskChip` | hover lift `-4 px` (180 ms), press `0.97` (90 ms / 260 ms `spring-ish`) | `hover` + `press` | animated |
| Global Controls | `ToggleSwitch` | thumb `x` 220 ms `spring-ish`, press scale `0.90` | `glide` + `press` | animated |
| Global Controls | `SearchBox` (focus border, icon tint, placeholder, clear btn) | static focus border/tint, `if` swap for placeholder and clear button | `emphasis` + `enter`/`exit` | **none** |
| Global Controls | Tooltips | no rendered tooltip component in `.slint` (unused prop only on `IconBtn`) | `enter` + `exit` (when added) | **none** (not rendered) |
| Desk | `RecentDocCard`, `NotePreviewCard` | stagger fade + `24 px` up (40 ms, max 8); hover lift `-4 px` (180 ms); press `0.97` / spring | `enter` + `hover` + `press` | animated |
| Desk | Filter chips (`All`, `PDFs`, `Office`, `Notes`, `Checklists`) | `DeskChip` lift + spring press | `hover` + `press` | animated |
| Desk | Empty state panel & search/filter grid swaps | static | left static (already inside Desk view transition) | **none** |
| Tools | `ToolBentoTile` (7 bento tiles) | stagger fade + `24 px` up (40 ms, max 8); hover lift `-4 px` (180 ms); press `0.97` / spring | `enter` + `hover` + `press` | animated |
| Tools Dialogs | Tool modal option chips (`DeskChip`), `CandyPill`, `IconBtn` | animated via shared components | `hover` + `press` | animated |
| Tools Dialogs | Tool modal password inputs (`tool-open-password`, `tool-confirm-password`, `tool-owner-password`) & page spec input | static border on focus | `emphasis` | **none** |
| Tools Dialogs | Tool modal progress bar fill | width jumps directly per worker event | `glide` | **none** |
| Notes & Lists | `OrgRow` (Views, Lists, Tags) & remove trash btn | hover bg 180 ms, press `0.97` / spring; trash pops via `if` | `hover` + `press` + `emphasis` | partial (**none** on trash fade / active border) |
| Notes & Lists | Inline add-list / add-tag inputs (`adding-list`, `adding-tag`, popup equivalents) | pop in/out via `if` | `enter` + `exit` | **none** |
| Notes & Lists | `TaskCard`, `StickyCard`, `+ New Task`, `+ New Sticky` | hover lift `-4 px` (180 ms), press `0.97` / spring; action icons fade 120 ms, press `0.97` | `hover` + `press` + `emphasis` | animated |
| Notes & Lists | Task editor checklist rows (`sub-row-ta`) & checkbox fill | static hover bg, instant `if sub.done:` checkmark swap | `hover` + `emphasis` | **none** |
| Notes & Lists | Task editor notes/due inputs & Sticky editor title/body focus | static border/bg on focus | `emphasis` | **none** |
| Notes & Lists | Sticky editor color swatches (8) | press `0.97` / spring; border/selection ring snaps | `press` + `emphasis` | partial (**none** on active border/ring) |
| Notes & Lists | Task editor list / due / tag inline pills | hover bg 180 ms, press `0.97` / spring | `hover` + `press` | animated |
| Notes & Lists | View-mode switches (`All`/`Today`/`Upcoming`/`Sticky Wall`/`Completed`) | grid swaps via `if` | `enter` (gentle fade) | **none** |
| Viewer (PDF / Word / PPTX) | Multi-doc tab bar & sheet tab bar | active indicator glides 240 ms `ease-out-expo`; closing tab collapses width + fades 200 ms | `glide` + `exit` | animated |
| Viewer (PDF / Word / PPTX) | PDF / Word / PPTX page slices | sharp render cross-fades 160 ms `ease-out-expo` over low-res cached render | `enter` | animated |
| Viewer (PDF / Word / PPTX) | Top header bar buttons & `ToolbarDropBtn` | `IconBtn`, `CandyPill`, `ToolbarDropBtn` hover bg 180 ms, press `0.97` / spring | `hover` + `press` | animated |
| Viewer (PDF / Word / PPTX) | Floating editing tool pill (normal & fullscreen) | fade + `12 px` slide (`280 ms` in / `180 ms` out) | `enter` + `exit` | animated |
| Viewer (PDF / Word / PPTX) | Tool pill buttons (`hl-swatch-btn`, zoom `%`, `S/M/L`, `B`/`I`) | hover bg 180 ms, press `0.97` / spring | `hover` + `press` | animated |
| Viewer (PDF / Word / PPTX) | Popovers (Highlight swatches, Pages menu, Draw bar, Search, Insert Text, Properties, Fill/Ink palettes) | fade + `±8 px` slide (`200 ms` in / `140 ms` out); `DropdownRow` hover/press | `enter` + `exit` + `hover` + `press` | animated |
| Viewer (PDF / Word / PPTX) | Insert Text input focus border & `added-text-items` rows | static focus border, row hover/active bg, no press scale | `emphasis` + `hover` + `press` | **none** |
| Viewer (PDF / Word / PPTX) | Page Manager grid cards & checkboxes | `x`/`y` reorder animates 120 ms; hover bg, selection border, and tick snap | `glide` + `hover` + `emphasis` | partial (**none** on checkbox/border/hover) |
| Viewer (PPTX) | Left slide strip panel (`slide-strip-open`) | pops open/shut via `if` | `enter` + `exit` (`glide` width) | **none** |
| Viewer (PPTX) | Slide strip thumbnails (`slide-thumbs`) | static border/bg on hover and active selection | `hover` + `press` + `emphasis` | **none** |
| Viewer (PPTX) | Bottom speaker notes bar (`notes-bar-open`) | pops open/shut via `if` | `enter` + `exit` (`glide` height) | **none** |
| Viewer (PDF / Word / PPTX) | Vertical & horizontal reader scrollbars (`thumb-pill`, `hthumb`) | only `x`/`y` animate on engage; `width`/`height` snap; preview card fades 200 ms | `glide` + `emphasis` | partial (**none** on `width`/`height` & shadow) |
| Spreadsheet | Toolbar buttons (`B`, `I`, `fill-btn`, `ink-btn`, `±Row`, `±Col`, `A→Z`, `Z→A`, `IconBtn`) | hover bg 180 ms, press `0.97` / spring | `hover` + `press` | animated |
| Spreadsheet | Color palette swatches (`fill-pal`, `ink-pal`) | press `0.97` / spring | `press` | animated |
| Spreadsheet | Formula bar focus border | static border on focus | `emphasis` | **none** |
| Spreadsheet | Corner square, column/row headers, resize divider | static hover/active tint and resize bar | `hover` + `emphasis` | **none** |
| Spreadsheet | Grid cells, active cell outline (`sheet-sel-*`), range highlight (`sheet-range-*`) | static | left static (virtualized viewport; animating lags behind scroll) | **none** (static by design) |
| Spreadsheet | Inline cell editor (`sheet-editing`) | pops in/out via `if` | left static (instant Excel-style typing latency) | **none** (static by design) |
| Spreadsheet | Vertical & horizontal scrollbars (`sheet-vsb`, `sheet-hsb`) | only `x`/`y` animate on engage; `width`/`height`/color snap | `glide` + `emphasis` | partial (**none** on `width`/`height`/colors) |
| Presentation Mode | Stage (`present-stage`), blackout curtain (`present-blackout`), laser dot (`present-laser`) | pop in/out via `if` | `enter` + `exit` (fade) | **none** |
| Presentation Mode | Auto-hiding presentation control pill & buttons | fade + `12 px` slide (`280 ms` in / `180 ms` out); buttons hover/press | `enter` + `exit` + `hover` + `press` | animated |
| Settings | `SettingsNavRow` (6 section buttons) | hover bg 180 ms, press `0.97` / spring | `hover` + `press` + `emphasis` | animated |
| Settings | Section detail pane (`active-section` 0..5, `show-licenses`) | swaps instantaneously via `if` | `enter` (fade + slight shift) | **none** |
| Settings | `SettingRow` controls (`DeskChip`, `ToggleSwitch`, `SwatchDot`, `CandyPill`, apply-zoom btn) | animated via shared components | `hover` + `press` + `glide` | animated |
| Settings | Default Zoom text input focus border | static border on focus | `emphasis` | **none** |
| Modals (PDF) | Split / Signature / Forms text inputs & draw pad border | static border on focus | `emphasis` | **none** |
