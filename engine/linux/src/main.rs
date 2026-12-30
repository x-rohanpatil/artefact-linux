//! Paperfall Linux Desktop Application
//!
//! Unofficial native Wayland/Linux desktop port of Artefact, built with Slint + `ashpd`
//! (XDG Desktop Portals) and linked directly to the Artefact Rust core (`artefact-mobile` /
//! `pdfcraft-*` / WordCraft / DeckCraft / GridCraft / LightCraft) with zero FFI overhead.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod deck_session;
mod engine_bridge;
mod models;
mod portal;
mod reader_viewport;
mod render_util;
mod storage;
#[cfg(target_os = "linux")]
mod wayland_gestures;
#[cfg(target_os = "windows")]
mod windows_gestures;
mod worker;

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicI8, AtomicU64, Ordering};
use std::time::Duration;

use artefact::{CellSpan, CellView, CommentInfo, DocumentInfo, DocumentKind, OutlineEntry, PageInfo, SearchHit, SheetInfo, SheetStats, TextRange};
use chrono::Datelike;
#[cfg(target_os = "linux")]
use raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle};
use slint::winit_030::{EventResult, WinitWindowAccessor, winit::event::WindowEvent};
use slint::{ComponentHandle, Image, Model, ModelRc, Timer, TimerMode, VecModel, Weak};

struct UiContext {
    ui_weak: Weak<MainWindow>,
    state: Rc<RefCell<AppState>>,
    engine: Arc<EngineBridge>,
    worker: Arc<WorkerPool>,
    req_counter: Arc<AtomicU64>,
    backdrop_req_id: Arc<AtomicU64>,
}

thread_local! {
    static UI_CTX: RefCell<Option<UiContext>> = const { RefCell::new(None) };
}

use crate::engine_bridge::EngineBridge;
use crate::models::{AppSettings, LibraryData, Note, NoteKind, PinnedWorkspace, RecentFile, SubTask, TaskItem, TaskList, ThemeChoice};
use crate::reader_viewport::{DocLayout, MAX_ZOOM_PCT, MIN_ZOOM_PCT, PageCache, compute_layout, raster_scale_for_page, zoom_bucket};
use crate::render_util::{col_label, file_kind_badge, format_date_ms, format_relative_ms, format_size, to_slint_image};
use crate::storage::AppPaths;
use crate::worker::{WorkerEvent, WorkerJob, WorkerPool};

slint::include_modules!();

const SHEET_ROW_H: f32 = 28.0;
const SHEET_MIN_COL_W: f32 = 40.0;
const SHEET_MAX_COL_W: f32 = 900.0;
const SHEET_DEFAULT_COL_W: f32 = 116.0;

#[derive(Clone)]
struct SheetViewState {
    total_rows: u32,
    total_cols: u32,
    col_widths_px: Vec<f32>,
    col_offsets_px: Vec<f32>,
    scroll_x: f32,
    scroll_y: f32,
    viewport_w: f32,
    viewport_h: f32,
    sel_anchor_row: u32,
    sel_anchor_col: u32,
    sel_row: u32,
    sel_col: u32,
    sel_end_row: u32,
    sel_end_col: u32,
    selecting: bool,
    editing: bool,
    formula_dirty: bool,
    edit_original: String,
    last_window: Option<(u32, u32, u32, u32)>,
    visible_cells: HashMap<(u32, u32), CellView>,
    find_hits: Vec<CellSpan>,
    find_hit_set: HashSet<(u32, u32)>,
    find_active_idx: i32,
    find_query: String,
    active_bold: bool,
    active_italic: bool,
    active_align: String,
    stats_text: String,
}

impl Default for SheetViewState {
    fn default() -> Self {
        let mut s = Self {
            total_rows: 100,
            total_cols: 26,
            col_widths_px: vec![SHEET_DEFAULT_COL_W; 26],
            col_offsets_px: Vec::new(),
            scroll_x: 0.0,
            scroll_y: 0.0,
            viewport_w: 1000.0,
            viewport_h: 600.0,
            sel_anchor_row: 0,
            sel_anchor_col: 0,
            sel_row: 0,
            sel_col: 0,
            sel_end_row: 0,
            sel_end_col: 0,
            selecting: false,
            editing: false,
            formula_dirty: false,
            edit_original: String::new(),
            last_window: None,
            visible_cells: HashMap::new(),
            find_hits: Vec::new(),
            find_hit_set: HashSet::new(),
            find_active_idx: -1,
            find_query: String::new(),
            active_bold: false,
            active_italic: false,
            active_align: "l".into(),
            stats_text: String::new(),
        };
        s.rebuild_offsets();
        s
    }
}

impl SheetViewState {
    fn rebuild_offsets(&mut self) {
        self.col_offsets_px.clear();
        self.col_offsets_px.reserve(self.col_widths_px.len() + 1);
        let mut acc = 0.0f32;
        self.col_offsets_px.push(0.0);
        for &w in &self.col_widths_px {
            acc += w.max(SHEET_MIN_COL_W);
            self.col_offsets_px.push(acc);
        }
    }

    fn content_w(&self) -> f32 {
        self.col_offsets_px.last().copied().unwrap_or(0.0)
    }

    fn content_h(&self) -> f32 {
        (self.total_rows as f32) * SHEET_ROW_H
    }

    fn selection_span(&self) -> CellSpan {
        let r0 = self.sel_anchor_row.min(self.sel_end_row).min(self.total_rows.saturating_sub(1));
        let r1 = self.sel_anchor_row.max(self.sel_end_row).min(self.total_rows.saturating_sub(1));
        let c0 = self.sel_anchor_col.min(self.sel_end_col).min(self.total_cols.saturating_sub(1));
        let c1 = self.sel_anchor_col.max(self.sel_end_col).min(self.total_cols.saturating_sub(1));
        CellSpan { row0: r0, col0: c0, row1: r1, col1: c1 }
    }

    fn col_at_x(&self, content_x: f32) -> u32 {
        if self.col_widths_px.is_empty() {
            return 0;
        }
        let x = content_x.max(0.0);
        let pos = self.col_offsets_px.partition_point(|&off| off <= x);
        pos.saturating_sub(1).min(self.col_widths_px.len() - 1) as u32
    }

    fn row_at_y(&self, content_y: f32) -> u32 {
        if self.total_rows == 0 {
            return 0;
        }
        let r = (content_y.max(0.0) / SHEET_ROW_H).floor() as u32;
        r.min(self.total_rows - 1)
    }

    fn ensure_cell_visible(&mut self, row: u32, col: u32, center: bool) {
        let vw = self.viewport_w.max(120.0);
        let vh = self.viewport_h.max(80.0);
        let r_top = (row as f32) * SHEET_ROW_H;
        let r_bot = r_top + SHEET_ROW_H;
        let c_idx = (col as usize).min(self.col_widths_px.len().saturating_sub(1));
        let c_left = self.col_offsets_px.get(c_idx).copied().unwrap_or(0.0);
        let c_right = c_left + self.col_widths_px.get(c_idx).copied().unwrap_or(SHEET_DEFAULT_COL_W);
        if center {
            self.scroll_y = r_top - (vh - SHEET_ROW_H) * 0.5;
            self.scroll_x = c_left - (vw - (c_right - c_left)) * 0.5;
        } else {
            if r_top < self.scroll_y {
                self.scroll_y = r_top;
            } else if r_bot > self.scroll_y + vh - 12.0 {
                self.scroll_y = r_bot - vh + 12.0;
            }
            if c_left < self.scroll_x {
                self.scroll_x = c_left;
            } else if c_right > self.scroll_x + vw - 12.0 {
                self.scroll_x = c_right - vw + 12.0;
            }
        }
        let max_sx = (self.content_w() - vw).max(0.0);
        let max_sy = (self.content_h() - vh).max(0.0);
        self.scroll_x = self.scroll_x.clamp(0.0, max_sx);
        self.scroll_y = self.scroll_y.clamp(0.0, max_sy);
    }

    fn apply_axes_pt(&mut self, col_widths_pt: &[f32], total_rows: u32, total_cols: u32) {
        self.total_rows = total_rows.max(100);
        let cols_len = total_cols.clamp(26, 512) as usize;
        self.total_cols = cols_len as u32;
        self.col_widths_px = (0..cols_len)
            .map(|c| {
                let pt = col_widths_pt.get(c).copied().unwrap_or(48.0);
                let px = pt / 0.75;
                // Promote GridCraft's cramped 64px default column width once to a comfortable 116px
                if (px - 64.0).abs() < 0.75 { SHEET_DEFAULT_COL_W } else { px.clamp(SHEET_MIN_COL_W, SHEET_MAX_COL_W) }
            })
            .collect();
        self.rebuild_offsets();
        self.sel_row = self.sel_row.min(self.total_rows - 1);
        self.sel_col = self.sel_col.min(self.total_cols - 1);
        self.sel_anchor_row = self.sel_anchor_row.min(self.total_rows - 1);
        self.sel_anchor_col = self.sel_anchor_col.min(self.total_cols - 1);
        self.sel_end_row = self.sel_end_row.min(self.total_rows - 1);
        self.sel_end_col = self.sel_end_col.min(self.total_cols - 1);
    }
}

fn sync_vec_model<T: Clone + PartialEq + 'static>(model: &VecModel<T>, items: Vec<T>) {
    let old_len = model.row_count();
    let new_len = items.len();
    let shared = old_len.min(new_len);
    for (i, item) in items.iter().take(shared).enumerate() {
        if model.row_data(i).as_ref() != Some(item) {
            model.set_row_data(i, item.clone());
        }
    }
    if new_len > old_len {
        for item in items.into_iter().skip(old_len) {
            model.push(item);
        }
    } else if old_len > new_len {
        for _ in new_len..old_len {
            model.remove(model.row_count() - 1);
        }
    }
}

fn rgb_to_slint(rgb: u32) -> slint::Color {
    slint::Color::from_rgb_u8(((rgb >> 16) & 0xFF) as u8, ((rgb >> 8) & 0xFF) as u8, (rgb & 0xFF) as u8)
}

fn rgb_luminance(rgb: u32) -> f32 {
    let r = ((rgb >> 16) & 0xFF) as f32 / 255.0;
    let g = ((rgb >> 8) & 0xFF) as f32 / 255.0;
    let b = (rgb & 0xFF) as f32 / 255.0;
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

fn safe_sheet_ink(ink: u32, fill: Option<u32>, dark_canvas: bool) -> (bool, slint::Color) {
    let bg_is_light = match fill {
        Some(f) => rgb_luminance(f) > 0.5,
        None => !dark_canvas,
    };
    if bg_is_light {
        if ink == 0 {
            return if dark_canvas { (true, rgb_to_slint(0x1E293B)) } else { (false, slint::Color::default()) };
        }
        let rgb = if rgb_luminance(ink) > 0.75 { 0x1E293B } else { ink };
        (true, rgb_to_slint(rgb))
    } else if ink == 0 {
        if dark_canvas { (false, slint::Color::default()) } else { (true, rgb_to_slint(0xF1F5F9)) }
    } else if fill.is_none() && rgb_luminance(ink) < 0.25 {
        (true, rgb_to_slint(0xF1F5F9))
    } else {
        (true, rgb_to_slint(ink))
    }
}

fn format_sheet_num(v: f64) -> String {
    if !v.is_finite() {
        return v.to_string();
    }
    let neg = v < 0.0;
    let abs = v.abs();
    let s = if (abs - abs.round()).abs() < 1e-9 && abs < 1e15 {
        format!("{:.0}", abs.round())
    } else {
        let raw = format!("{abs:.2}");
        raw.trim_end_matches('0').trim_end_matches('.').to_string()
    };
    let (int_part, frac_part) = match s.split_once('.') {
        Some((i, f)) => (i, Some(f)),
        None => (s.as_str(), None),
    };
    let mut with_commas = String::with_capacity(int_part.len() + int_part.len() / 3);
    for (i, ch) in int_part.chars().enumerate() {
        if i > 0 && (int_part.len() - i) % 3 == 0 {
            with_commas.push(',');
        }
        with_commas.push(ch);
    }
    if neg {
        with_commas.insert(0, '-');
    }
    if let Some(f) = frac_part {
        if !f.is_empty() {
            with_commas.push('.');
            with_commas.push_str(f);
        }
    }
    with_commas
}

fn format_sheet_stats(stats: &SheetStats, range_cells: u64) -> String {
    if range_cells <= 1 && stats.numbers == 0 {
        return String::new();
    }
    let mut parts = Vec::with_capacity(3);
    if stats.filled > 0 || range_cells > 1 {
        parts.push(format!("Count: {}", stats.filled));
    }
    if stats.numbers > 0 {
        parts.push(format!("Sum: {}", format_sheet_num(stats.sum)));
        let avg = stats.sum / (stats.numbers as f64);
        parts.push(format!("Avg: {}", format_sheet_num(avg)));
    }
    parts.join("  ·  ")
}

fn sheet_update_selection_stats(ui: &MainWindow, state: &mut AppState, engine: &EngineBridge) {
    let Some(doc) = state.active_doc.as_ref() else {
        return;
    };
    if doc.kind != DocumentKind::Sheets {
        return;
    }
    let doc_id = doc.id;
    let sheet = state.active_sheet;
    let span = state.sheet_view.selection_span();
    let count = (u64::from(span.row1.saturating_sub(span.row0)) + 1) * (u64::from(span.col1.saturating_sub(span.col0)) + 1);
    let text = engine.sheet_stats(doc_id, sheet, span).map(|s| format_sheet_stats(&s, count)).unwrap_or_default();
    state.sheet_view.stats_text = text.clone();
    ui.set_sheet_stats_text(text.into());
}

fn sheet_sync_formula_and_format(ui: &MainWindow, state: &mut AppState, engine: &EngineBridge, update_formula: bool) {
    let Some(doc) = state.active_doc.as_ref() else {
        return;
    };
    if doc.kind != DocumentKind::Sheets {
        return;
    }
    let doc_id = doc.id;
    let sheet = state.active_sheet;
    let r = state.sheet_view.sel_row;
    let c = state.sheet_view.sel_col;
    state.selected_row = r;
    state.selected_col = c;
    ui.set_selected_row(r as i32);
    ui.set_selected_col(c as i32);
    ui.set_selected_cell_ref(format!("{}{}", col_label(c), r + 1).into());
    if update_formula {
        let val = engine.sheet_input(doc_id, sheet, r, c).unwrap_or_default();
        ui.set_formula_text(val.into());
    }
    let (bold, italic, align) =
        state.sheet_view.visible_cells.get(&(r, c)).map(|cv| (cv.bold, cv.italic, cv.align.clone())).unwrap_or((false, false, "l".into()));
    state.sheet_view.active_bold = bold;
    state.sheet_view.active_italic = italic;
    state.sheet_view.active_align = align.clone();
    ui.set_sheet_active_bold(bold);
    ui.set_sheet_active_italic(italic);
    ui.set_sheet_active_align(align.into());
}

fn sheet_sync_viewport(ui: &MainWindow, state: &mut AppState, engine: &EngineBridge, force_fetch: bool) {
    let Some(doc) = state.active_doc.as_ref() else {
        return;
    };
    if doc.kind != DocumentKind::Sheets {
        return;
    }
    let doc_id = doc.id;
    let sheet = state.active_sheet;
    let sv = &mut state.sheet_view;
    let vw = sv.viewport_w.max(120.0);
    let vh = sv.viewport_h.max(80.0);
    let max_sx = (sv.content_w() - vw).max(0.0);
    let max_sy = (sv.content_h() - vh).max(0.0);
    sv.scroll_x = sv.scroll_x.clamp(0.0, max_sx);
    sv.scroll_y = sv.scroll_y.clamp(0.0, max_sy);

    let total_rows = sv.total_rows.max(1);
    let total_cols = sv.total_cols.max(1);
    let first_row = (sv.scroll_y / SHEET_ROW_H).floor().max(0.0) as u32;
    let vis_rows = ((vh / SHEET_ROW_H).ceil() as u32 + 4).min(80).min(total_rows);
    let safe_r0 = first_row.min(total_rows.saturating_sub(vis_rows));
    let safe_r1 = (safe_r0 + vis_rows).min(total_rows).saturating_sub(1);

    let first_col = sv.col_at_x(sv.scroll_x);
    let mut last_col = first_col;
    let right_edge = sv.scroll_x + vw;
    while last_col + 1 < total_cols {
        let next_left = sv.col_offsets_px.get(last_col as usize + 1).copied().unwrap_or(f32::MAX);
        if next_left >= right_edge {
            break;
        }
        last_col += 1;
    }
    last_col = (last_col + 2).min(total_cols - 1);
    let vis_cols = (last_col.saturating_sub(first_col) + 1).min(48);
    let safe_c0 = first_col.min(total_cols.saturating_sub(vis_cols));
    let safe_c1 = (safe_c0 + vis_cols).min(total_cols).saturating_sub(1);

    let win = (safe_r0, safe_r1, safe_c0, safe_c1);
    if force_fetch || sv.last_window != Some(win) {
        sv.visible_cells.clear();
        if let Ok(cells) =
            engine.sheet_cells_range(doc_id, sheet, safe_r0, safe_r1.saturating_sub(safe_r0) + 1, safe_c0, safe_c1.saturating_sub(safe_c0) + 1)
        {
            for cv in cells {
                sv.visible_cells.insert((cv.row, cv.col), cv);
            }
        }
        sv.last_window = Some(win);
    }

    let span = sv.selection_span();
    let sx = sv.scroll_x;
    let sy = sv.scroll_y;

    let col_headers: Vec<GridColHeader> = (safe_c0..=safe_c1)
        .map(|c| {
            let x = sv.col_offsets_px.get(c as usize).copied().unwrap_or(0.0) - sx;
            let w = sv.col_widths_px.get(c as usize).copied().unwrap_or(SHEET_DEFAULT_COL_W);
            GridColHeader { index: c as i32, label: col_label(c).into(), x, width: w, is_selected: c >= span.col0 && c <= span.col1 }
        })
        .collect();

    let row_headers: Vec<GridRowHeader> = (safe_r0..=safe_r1)
        .map(|r| GridRowHeader {
            index: r as i32,
            label: (r + 1).to_string().into(),
            y: (r as f32) * SHEET_ROW_H - sy,
            height: SHEET_ROW_H,
            is_selected: r >= span.row0 && r <= span.row1,
        })
        .collect();

    let active_hit_pos = if sv.find_active_idx >= 0 { sv.find_hits.get(sv.find_active_idx as usize).map(|h| (h.row0, h.col0)) } else { None };

    let dark_canvas = ui.get_dark_mode();
    let mut cell_items: Vec<GridCellData> = Vec::with_capacity(sv.visible_cells.len() + 8);
    let mut rendered_keys: HashSet<(u32, u32)> = HashSet::with_capacity(sv.visible_cells.len());
    for (&(r, c), cv) in &sv.visible_cells {
        if r < safe_r0 || r > safe_r1 || c < safe_c0 || c > safe_c1 {
            continue;
        }
        rendered_keys.insert((r, c));
        let x = sv.col_offsets_px.get(c as usize).copied().unwrap_or(0.0) - sx;
        let w = sv.col_widths_px.get(c as usize).copied().unwrap_or(SHEET_DEFAULT_COL_W);
        let y = (r as f32) * SHEET_ROW_H - sy;
        let is_match = sv.find_hit_set.contains(&(r, c));
        let is_active_match = active_hit_pos == Some((r, c));
        let align = match cv.align.as_str() {
            "c" => 1,
            "r" => 2,
            _ => 0,
        };
        let (has_ink, ink) = safe_sheet_ink(cv.ink, cv.fill, dark_canvas);
        cell_items.push(GridCellData {
            row: r as i32,
            col: c as i32,
            x,
            y,
            width: w,
            height: SHEET_ROW_H,
            text: cv.text.clone().into(),
            bold: cv.bold,
            italic: cv.italic,
            align,
            has_fill: cv.fill.is_some(),
            fill: cv.fill.map(rgb_to_slint).unwrap_or_default(),
            has_ink,
            ink,
            is_match,
            is_active_match,
        });
    }
    // Guarantee find highlights show even if a matched cell had empty display style
    for h in &sv.find_hits {
        let (r, c) = (h.row0, h.col0);
        if r < safe_r0 || r > safe_r1 || c < safe_c0 || c > safe_c1 || rendered_keys.contains(&(r, c)) {
            continue;
        }
        let x = sv.col_offsets_px.get(c as usize).copied().unwrap_or(0.0) - sx;
        let w = sv.col_widths_px.get(c as usize).copied().unwrap_or(SHEET_DEFAULT_COL_W);
        let y = (r as f32) * SHEET_ROW_H - sy;
        cell_items.push(GridCellData {
            row: r as i32,
            col: c as i32,
            x,
            y,
            width: w,
            height: SHEET_ROW_H,
            text: "".into(),
            bold: false,
            italic: false,
            align: 0,
            has_fill: false,
            fill: slint::Color::default(),
            has_ink: false,
            ink: slint::Color::default(),
            is_match: true,
            is_active_match: active_hit_pos == Some((r, c)),
        });
    }

    sync_vec_model(&state.grid_cols_model, col_headers);
    sync_vec_model(&state.grid_rows_model, row_headers);
    sync_vec_model(&state.grid_cells_model, cell_items);

    let sel_x = sv.col_offsets_px.get(sv.sel_col as usize).copied().unwrap_or(0.0) - sx;
    let sel_w = sv.col_widths_px.get(sv.sel_col as usize).copied().unwrap_or(SHEET_DEFAULT_COL_W);
    let sel_y = (sv.sel_row as f32) * SHEET_ROW_H - sy;
    let rng_x = sv.col_offsets_px.get(span.col0 as usize).copied().unwrap_or(0.0) - sx;
    let rng_x2 = sv.col_offsets_px.get(span.col1 as usize + 1).copied().unwrap_or(rng_x + sel_w) - sx;
    let rng_y = (span.row0 as f32) * SHEET_ROW_H - sy;
    let rng_h = ((span.row1.saturating_sub(span.row0) + 1) as f32) * SHEET_ROW_H;
    let has_range = span.row1 > span.row0 || span.col1 > span.col0;

    ui.set_sheet_content_w(sv.content_w());
    ui.set_sheet_content_h(sv.content_h());
    ui.set_sheet_scroll_x(sx);
    ui.set_sheet_scroll_y(sy);
    ui.set_sheet_sel_x(sel_x);
    ui.set_sheet_sel_y(sel_y);
    ui.set_sheet_sel_w(sel_w);
    ui.set_sheet_sel_h(SHEET_ROW_H);
    ui.set_sheet_range_x(rng_x);
    ui.set_sheet_range_y(rng_y);
    ui.set_sheet_range_w((rng_x2 - rng_x).max(0.0));
    ui.set_sheet_range_h(rng_h);
    ui.set_sheet_has_range(has_range);
    ui.set_sheet_find_count(sv.find_hits.len() as i32);
    ui.set_sheet_find_active(sv.find_active_idx);
}

fn sheet_commit_if_editing(ui: &MainWindow, state: &mut AppState, engine: &EngineBridge) {
    if !state.sheet_view.editing && !state.sheet_view.formula_dirty {
        return;
    }
    let val = ui.get_formula_text().to_string();
    let original = std::mem::take(&mut state.sheet_view.edit_original);
    let was_formula_dirty = state.sheet_view.formula_dirty;
    state.sheet_view.editing = false;
    state.sheet_view.formula_dirty = false;
    ui.set_sheet_editing(false);
    if !was_formula_dirty && val == original {
        return;
    }
    let Some((doc_id, sheet)) = state.active_doc.as_ref().map(|d| (d.id, state.active_sheet)) else {
        return;
    };
    let (r, c) = (state.sheet_view.sel_row, state.sheet_view.sel_col);
    if let Ok(cur_raw) = engine.sheet_input(doc_id, sheet, r, c) {
        if val == cur_raw {
            return;
        }
    }
    if let Err(e) = engine.sheet_set_cell(doc_id, sheet, r, c, &val) {
        show_toast(ui, state, e.to_string(), true);
        return;
    }
    if let Ok(info) = engine.document(doc_id) {
        sync_doc_meta(ui, &info);
        state.active_doc = Some(info);
    }
    sheet_sync_viewport(ui, state, engine, true);
    sheet_update_selection_stats(ui, state, engine);
}

fn sheet_reload_metadata_and_view(ui: &MainWindow, state: &mut AppState, engine: &EngineBridge, reload_axes: bool) {
    let Some(doc_id) = state.active_doc.as_ref().map(|d| d.id) else {
        return;
    };
    let sheet = state.active_sheet;
    if let Ok(all_sheets) = engine.sheets(doc_id) {
        if let Some(info) = all_sheets.get(sheet as usize).cloned() {
            state.sheets = all_sheets;
            let total_rows = info.rows.max(100);
            let total_cols = info.cols.clamp(26, 512);
            if reload_axes {
                let col_widths_pt = engine
                    .sheet_axes_range(doc_id, sheet, 0, 1, 0, total_cols)
                    .map(|a| a.col_widths)
                    .unwrap_or_else(|_| vec![48.0; total_cols as usize]);
                state.sheet_view.apply_axes_pt(&col_widths_pt, total_rows, total_cols);
            } else {
                state.sheet_view.total_rows = total_rows;
                state.sheet_view.total_cols = total_cols;
            }
            ui.set_active_sheet(sheet as i32);
            ui.set_active_sheet_name(info.name.into());
            ui.set_sheet_row_count(info.rows as i32);
            ui.set_sheet_col_count(info.cols as i32);
        }
    }
    sheet_sync_viewport(ui, state, engine, true);
    sheet_sync_formula_and_format(ui, state, engine, true);
    sheet_update_selection_stats(ui, state, engine);
    if let Ok(info) = engine.document(doc_id) {
        sync_doc_meta(ui, &info);
        state.active_doc = Some(info);
    }
}

/// Independent open-document session state so multiple files stay open with their own
/// scroll position, zoom, page, view mode, search hits, and sheet selection.
struct OpenDocTab {
    info: DocumentInfo,
    path: String,
    pages: Vec<PageInfo>,
    outline: Vec<OutlineEntry>,
    comments: Vec<CommentInfo>,
    sheets: Vec<SheetInfo>,
    active_sheet: u32,
    selected_row: u32,
    selected_col: u32,
    sheet_view: SheetViewState,
    current_page: u32,
    zoom_pct: i32,
    zoom_f: f32,
    scroll_x: f32,
    scroll_y: f32,
    view_mode: i32,
    search_query: String,
    search_hits: Vec<SearchHit>,
    active_hit_idx: i32,
    last_page_text: String,
    last_slide_notes: String,
    word_page_rotations: HashMap<u32, i32>,
    deck_session: Option<deck_session::DeckSession>,
    dirty: bool,
    closing: bool,
}

struct AppState {
    paths: AppPaths,
    settings: AppSettings,
    library: LibraryData,
    thumbs: HashMap<String, Image>,
    failed_thumbs: HashSet<String>,
    skeleton_timer: Timer,
    open_docs: Vec<OpenDocTab>,
    active_doc_idx: Option<usize>,
    pending_close_doc_idx: Option<usize>,
    closing_timers: HashMap<u64, Timer>,
    tool_files: Vec<String>,
    toast_result_path: Option<(String, bool)>,
    active_doc: Option<DocumentInfo>,
    active_doc_path: Option<String>,
    pending_password_path: Option<String>,
    doc_pages: Vec<PageInfo>,
    word_page_rotations: HashMap<u32, i32>,
    deck_session: Option<deck_session::DeckSession>,
    doc_outline: Vec<OutlineEntry>,
    doc_comments: Vec<CommentInfo>,
    search_query: String,
    search_hits: Vec<SearchHit>,
    active_hit_idx: i32,
    page_manager_selected: HashSet<u32>,
    // On-canvas PDF text selection state
    sel_page: Option<u32>,
    sel_anchor_glyph: Option<u32>,
    sel_end_glyph: Option<u32>,
    sel_rects: Vec<[f32; 4]>,
    sel_text: String,
    // Page-point anchor & focus for native WordCraft selection (`caret.set` + `extend`)
    sel_word_anchor: Option<(u32, f32, f32)>,
    sel_word_focus: Option<(u32, f32, f32)>,
    // Immediate translucent markup preview overlays cleared seamlessly when PageRendered arrives
    pending_markups: Vec<(u64, u32, [f32; 4], slint::Color)>,
    // Freehand pencil drawing state (page-point coordinates)
    ink_page: Option<u32>,
    ink_stroke: Vec<[f32; 2]>,
    // Insert / Edit PDF text state
    pdf_text_pos: Option<(u32, f32, f32)>,
    added_texts: Vec<engine_bridge::AddedTextItem>,
    // Signature drawing pad (normalized 0..1 strokes)
    sig_strokes: Vec<Vec<[f32; 2]>>,
    // Cached form widgets for editing inside Form Fields modal
    form_widgets: Vec<(String, String, u32, String, bool, bool)>,
    layout: DocLayout,
    page_cache: PageCache,
    view_mode: i32, // 0=Vertical Continuous, 1=Horizontal Strip
    last_visible_key: Option<(u64, i32, i32, Vec<u32>)>,
    current_page: u32,
    zoom_pct: i32,
    zoom_f: f32,
    zoom_settling: bool,
    settle_render_timer: Timer,
    pill_hide_timer: Timer,
    thumb_hide_timer: Timer,
    thumb_preview_timer: Timer,
    thumb_dragging: bool,
    thumb_hovered: bool,
    present_hide_timer: Timer,
    present_pill_hovered: bool,
    present_prev_fullscreen: bool,
    hud_hovered: bool,
    dragging: bool,
    scroll_target_x: f32,
    scroll_target_y: f32,
    scroll_last_x: f32,
    scroll_last_y: f32,
    scroll_min_x: f32,
    scroll_min_y: f32,
    last_viewport_w: f32,
    last_viewport_h: f32,
    last_cursor_canvas_x: f32,
    last_cursor_canvas_y: f32,
    pinch_active: bool,
    pinch_start_zoom: f32,
    #[cfg(target_os = "windows")]
    canvas_origin_x: f32,
    #[cfg(target_os = "windows")]
    canvas_origin_y: f32,
    #[cfg(target_os = "windows")]
    zoom_target_f: f32,
    #[cfg(target_os = "windows")]
    zoom_anchor_x: f32,
    #[cfg(target_os = "windows")]
    zoom_anchor_y: f32,
    #[cfg(target_os = "windows")]
    zoom_anim_active: bool,
    #[cfg(target_os = "windows")]
    zoom_anim_timer: Timer,
    scroll_active: bool,
    scroll_timer: Timer,
    active_sheet: u32,
    sheets: Vec<SheetInfo>,
    selected_row: u32,
    selected_col: u32,
    sheet_view: SheetViewState,
    grid_cols_model: Rc<VecModel<GridColHeader>>,
    grid_rows_model: Rc<VecModel<GridRowHeader>>,
    grid_cells_model: Rc<VecModel<GridCellData>>,
    active_note_id: Option<String>,
    notes_view_mode: i32, // 0=All, 1=Today, 2=Upcoming, 3=Sticky Wall, 4=Notes, 5=Completed, 6=List, 7=Tag
    notes_active_list_id: String,
    notes_active_tag: String,
    inspector_kind: i32, // 0=none, 1=task, 2=note/sticky
    active_task_id: Option<String>,
    desk_filter: i32,
    desk_search: String,
    last_page_text: String,
    toast_timer: Timer,
}

fn kind_id(kind: DocumentKind) -> i32 {
    match kind {
        DocumentKind::Pdf => 0,
        DocumentKind::Word => 1,
        DocumentKind::Slides => 2,
        DocumentKind::Sheets => 3,
    }
}

fn doc_page_rotation(state: &AppState, page: u32) -> i32 {
    if state.active_doc.as_ref().map(|d| d.kind) == Some(DocumentKind::Word) { state.word_page_rotations.get(&page).copied().unwrap_or(0) } else { 0 }
}

fn apply_word_rotations(pages: &[PageInfo], rots: &HashMap<u32, i32>) -> Vec<PageInfo> {
    pages
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let mut out = p.clone();
            let deg = rots.get(&(i as u32)).copied().unwrap_or(0).rem_euclid(360);
            if deg == 90 || deg == 270 {
                std::mem::swap(&mut out.width, &mut out.height);
            }
            out.rotation = deg as u16;
            out
        })
        .collect()
}

fn apply_word_page_rotation_delta(state: &mut AppState, page: u32, delta_deg: i32) -> i32 {
    let prev = state.word_page_rotations.get(&page).copied().unwrap_or(0).rem_euclid(360);
    let next = (prev + delta_deg).rem_euclid(360);
    if next == 0 {
        state.word_page_rotations.remove(&page);
    } else {
        state.word_page_rotations.insert(page, next);
    }
    if let Some(p) = state.doc_pages.get_mut(page as usize) {
        let prev_odd = (prev / 90) & 1;
        let next_odd = (next / 90) & 1;
        if prev_odd != next_odd {
            std::mem::swap(&mut p.width, &mut p.height);
        }
        p.rotation = next as u16;
    }
    next
}

fn remap_word_rotations_move(rots: &mut HashMap<u32, i32>, from: usize, to: usize) {
    if rots.is_empty() || from == to {
        return;
    }
    let old: Vec<(u32, i32)> = rots.drain().collect();
    for (k, v) in old {
        let idx = k as usize;
        let new_idx = if idx == from {
            to
        } else if from < to && idx > from && idx <= to {
            idx - 1
        } else if to < from && idx >= to && idx < from {
            idx + 1
        } else {
            idx
        };
        rots.insert(new_idx as u32, v);
    }
}

fn remap_word_rotations_delete(rots: &mut HashMap<u32, i32>, deleted_sorted: &[u32]) {
    if rots.is_empty() || deleted_sorted.is_empty() {
        return;
    }
    let old: Vec<(u32, i32)> = rots.drain().collect();
    for (k, v) in old {
        if deleted_sorted.binary_search(&k).is_ok() {
            continue;
        }
        let shift = deleted_sorted.iter().take_while(|&&d| d < k).count() as u32;
        rots.insert(k - shift, v);
    }
}

static SYSTEM_DARK_CACHE: AtomicI8 = AtomicI8::new(-1);

fn cached_system_dark() -> bool {
    match SYSTEM_DARK_CACHE.load(Ordering::Acquire) {
        0 => false,
        1 => true,
        _ => portal::detect_system_dark_env().unwrap_or(false),
    }
}

fn resolve_dark(choice: ThemeChoice) -> bool {
    match choice {
        ThemeChoice::Light => false,
        ThemeChoice::Dark => true,
        ThemeChoice::System => cached_system_dark(),
    }
}

fn apply_invert_pdf_pages(u: &MainWindow, st: &Rc<RefCell<AppState>>, w: &Arc<WorkerPool>, rc: &Arc<AtomicU64>, enabled: bool) {
    let pdf_ids: Vec<u64> = {
        let mut s = st.borrow_mut();
        s.settings.reading_night_mode = enabled;
        let _ = s.paths.save_settings(&s.settings);
        s.open_docs.iter().filter(|d| d.info.kind == DocumentKind::Pdf).map(|d| d.info.id).collect()
    };
    w.set_invert_pdf_pages(enabled);
    w.bump_render_epoch();
    u.set_reading_night_mode(enabled);

    let mut s = st.borrow_mut();
    for id in &pdf_ids {
        s.page_cache.clear_doc(*id);
    }
    if s.active_doc.as_ref().is_some_and(|d| d.kind == DocumentKind::Pdf) {
        sync_visible_slices(u, &mut s, true);
        dispatch_visible_renders(u, &mut s, w, rc);
        if u.get_page_manager_open() {
            sync_page_manager(u, &mut s);
        }
    }
}

fn show_toast(ui: &MainWindow, state: &mut AppState, text: impl Into<String>, error: bool) {
    state.toast_result_path = None;
    ui.set_toast_has_result(false);
    ui.set_toast_text(text.into().into());
    ui.set_toast_error(error);
    ui.set_toast_visible(true);
    let weak = ui.as_weak();
    state.toast_timer.start(TimerMode::SingleShot, Duration::from_millis(2400), move || {
        if let Some(w) = weak.upgrade() {
            w.set_toast_visible(false);
            w.set_toast_has_result(false);
        }
    });
}

fn show_toast_with_result(ui: &MainWindow, state: &mut AppState, text: impl Into<String>, result_path: String, is_dir: bool) {
    state.toast_result_path = Some((result_path, is_dir));
    ui.set_toast_text(text.into().into());
    ui.set_toast_error(false);
    ui.set_toast_has_result(true);
    ui.set_toast_visible(true);
    let weak = ui.as_weak();
    state.toast_timer.start(TimerMode::SingleShot, Duration::from_millis(6000), move || {
        if let Some(w) = weak.upgrade() {
            w.set_toast_visible(false);
            w.set_toast_has_result(false);
        }
    });
}

fn tool_meta(kind_id: i32) -> (&'static str, &'static str, &'static str) {
    match kind_id {
        1 => ("Merge PDFs", "Combine two or more PDFs into one document.", "merged.pdf"),
        2 => ("Split PDF", "Split a PDF into smaller files every N pages.", "split"),
        3 => ("Images to PDF", "Convert PNG, JPEG, TIFF, GIF, or BMP images into a PDF.", "images.pdf"),
        4 => ("Export Office to PDF", "Convert .docx, .xlsx, .pptx, or .rtf to PDF.", "converted.pdf"),
        5 => ("Protect PDF", "Lock a PDF with a password so only people who know it can open it.", "protected.pdf"),
        6 => ("Unlock PDF", "Save a copy of this PDF without a password.", "unlocked.pdf"),
        7 => ("Rotate / Extract Pages", "Rotate pages or extract a page range into a new PDF.", "pages.pdf"),
        _ => ("Tool", "", "output.pdf"),
    }
}

fn sync_tool_files(ui: &MainWindow, state: &AppState) {
    let rows: Vec<slint::SharedString> = state.tool_files.iter().map(|s| s.clone().into()).collect();
    ui.set_tool_files(ModelRc::new(VecModel::from(rows)));
}

fn sync_workspaces(ui: &MainWindow, state: &AppState) {
    let rows: Vec<WorkspaceRow> = state
        .library
        .workspaces
        .iter()
        .map(|w| WorkspaceRow { id: w.id.clone().into(), name: w.name.clone().into(), path: w.path.clone().into() })
        .collect();
    ui.set_workspaces(ModelRc::new(VecModel::from(rows)));
}

const SKELETON_PULSE_TIMEOUT_MS: u64 = 3000;

fn start_skeleton_pulse(ui: &MainWindow, state: &mut AppState) {
    if state.settings.reduce_motion || state.settings.clean_appearance {
        state.skeleton_timer.stop();
        ui.set_skeleton_pulse(false);
        return;
    }
    ui.set_skeleton_pulse(true);
    let weak = ui.as_weak();
    state.skeleton_timer.start(TimerMode::SingleShot, Duration::from_millis(SKELETON_PULSE_TIMEOUT_MS), move || {
        if let Some(w) = weak.upgrade() {
            w.set_skeleton_pulse(false);
        }
    });
}

const MAX_CACHED_THUMBS: usize = 40;

fn prune_thumbs(state: &mut AppState) {
    let keep: HashSet<&str> = state.library.recents.iter().map(|r| r.path.as_str()).collect();
    state.thumbs.retain(|k, _| keep.contains(k.as_str()));
    state.failed_thumbs.retain(|k| keep.contains(k.as_str()));
    let cap = state.settings.recents_limit.clamp(10, 80).min(MAX_CACHED_THUMBS as i32) as usize;
    if state.thumbs.len() > cap {
        let keep_capped: HashSet<&str> = state.library.recents.iter().take(cap).map(|r| r.path.as_str()).collect();
        state.thumbs.retain(|k, _| keep_capped.contains(k.as_str()));
    }
}

fn update_recent_thumb_row(ui: &MainWindow, path: &str, thumb: Option<Image>, failed: bool) {
    let existing = ui.get_recents();
    if let Some(model) = existing.as_any().downcast_ref::<VecModel<RecentCardData>>() {
        for i in 0..model.row_count() {
            if let Some(mut row) = model.row_data(i) {
                if row.path.as_str() == path {
                    match thumb {
                        Some(img) => {
                            row.has_thumb = true;
                            row.thumb_failed = false;
                            row.thumb = img;
                        }
                        None => {
                            row.thumb_failed = failed;
                        }
                    }
                    model.set_row_data(i, row);
                    break;
                }
            }
        }
    }
}

fn sync_dashboard(ui: &MainWindow, state: &AppState) {
    let q = state.desk_search.trim().to_ascii_lowercase();
    let recents: Vec<RecentCardData> = state
        .library
        .recents
        .iter()
        .filter(|r| {
            let matches_filter = match state.desk_filter {
                1 => r.kind == "PDF",
                2 => matches!(r.kind.as_str(), "DOCX" | "DOC" | "ODT" | "RTF" | "PPTX" | "PPT" | "XLSX" | "XLSB" | "XLS" | "ODS" | "CSV" | "TSV"),
                _ => true,
            };
            let matches_q = q.is_empty() || r.name.to_ascii_lowercase().contains(&q);
            matches_filter && matches_q
        })
        .map(|r| {
            let thumb = state.thumbs.get(&r.path);
            RecentCardData {
                path: r.path.clone().into(),
                name: r.name.clone().into(),
                kind: r.kind.clone().into(),
                when_label: format_relative_ms(r.last_opened).into(),
                size_label: format_size(r.size_bytes).into(),
                pages_label: if r.page_count > 0 {
                    format!("{} page{}", r.page_count, if r.page_count == 1 { "" } else { "s" }).into()
                } else {
                    "".into()
                },
                pinned: r.pinned,
                has_thumb: thumb.is_some(),
                thumb_failed: state.failed_thumbs.contains(&r.path),
                thumb: thumb.cloned().unwrap_or_default(),
            }
        })
        .collect();
    ui.set_recents(ModelRc::new(VecModel::from(recents)));

    let mut desk_notes: Vec<NoteCardData> = state
        .library
        .notes
        .iter()
        .filter(|n| {
            let matches_filter = match state.desk_filter {
                3 => n.kind == NoteKind::Text,
                4 => n.kind == NoteKind::List,
                _ => true,
            };
            let matches_q = q.is_empty() || n.title.to_ascii_lowercase().contains(&q) || n.body.to_ascii_lowercase().contains(&q);
            matches_filter && matches_q
        })
        .map(|n| NoteCardData {
            id: n.id.clone().into(),
            title: n.title.clone().into(),
            summary: n.summary().into(),
            date_label: format_date_ms(n.updated).into(),
            is_list: n.kind == NoteKind::List,
            is_sticky: n.is_sticky,
            tone: n.tone,
            pinned: n.pinned,
        })
        .collect();
    if state.desk_filter == 0 || state.desk_filter == 4 {
        for t in state.library.tasks.iter().filter(|t| !t.archived) {
            if state.desk_filter == 0 && t.subtasks.is_empty() {
                continue;
            }
            let title = if t.title.trim().is_empty() { "Untitled Checklist" } else { t.title.as_str() };
            let matches_q = q.is_empty()
                || title.to_ascii_lowercase().contains(&q)
                || t.description.to_ascii_lowercase().contains(&q)
                || t.subtasks.iter().any(|st| st.text.to_ascii_lowercase().contains(&q));
            if !matches_q {
                continue;
            }
            let summary = if !t.subtasks.is_empty() {
                let done = t.subtasks.iter().filter(|st| st.done).count();
                format!("{}/{} completed", done, t.subtasks.len())
            } else if !t.description.trim().is_empty() {
                t.description.clone()
            } else {
                "Click to add checklist items".to_string()
            };
            desk_notes.push(NoteCardData {
                id: format!("task:{}", t.id).into(),
                title: title.into(),
                summary: summary.into(),
                date_label: format_date_ms(t.updated).into(),
                is_list: true,
                is_sticky: false,
                tone: 3,
                pinned: false,
            });
        }
    }
    ui.set_desk_notes(ModelRc::new(VecModel::from(desk_notes)));
}

fn today_iso() -> String {
    chrono::Local::now().format("%Y-%m-%d").to_string()
}

fn offset_iso(days: i64) -> String {
    (chrono::Local::now() + chrono::Duration::days(days)).format("%Y-%m-%d").to_string()
}

fn format_due_short(due: &str) -> String {
    let d = due.trim();
    if d.is_empty() {
        return String::new();
    }
    if let Ok(parsed) = chrono::NaiveDate::parse_from_str(d, "%Y-%m-%d") {
        let cur_year = chrono::Local::now().year();
        if parsed.year() == cur_year {
            return parsed.format("%b %-d").to_string();
        }
        return parsed.format("%b %-d, %Y").to_string();
    }
    d.to_string()
}

fn format_due_label(due: &str, today: &str, tomorrow: &str) -> (String, bool, bool) {
    let d = due.trim();
    if d.is_empty() {
        return (String::new(), false, false);
    }
    if d == today {
        return ("Today".into(), false, true);
    }
    if d == tomorrow {
        return ("Tomorrow".into(), false, false);
    }
    if d < today {
        return ("Overdue".into(), true, false);
    }
    (String::new(), false, false)
}

fn sync_notes_workspace(ui: &MainWindow, state: &AppState) {
    let today = today_iso();
    let tomorrow = offset_iso(1);
    let week = offset_iso(7);

    ui.set_today_iso(today.clone().into());
    ui.set_tomorrow_iso(tomorrow.clone().into());
    ui.set_week_iso(week.into());

    let count_all = state.library.tasks.iter().filter(|t| !t.archived).count() as i32;
    let count_today = state.library.tasks.iter().filter(|t| !t.archived && t.due_date == today).count() as i32;
    let count_upcoming =
        state.library.tasks.iter().filter(|t| !t.archived && !t.due_date.is_empty() && t.due_date.as_str() > today.as_str()).count() as i32;
    let count_completed = state.library.tasks.iter().filter(|t| t.archived || t.done).count() as i32;
    let count_stickies = state.library.notes.iter().filter(|n| n.kind == NoteKind::Text).count() as i32;

    ui.set_notes_view_mode(state.notes_view_mode);
    ui.set_notes_active_list_id(state.notes_active_list_id.clone().into());
    ui.set_notes_active_tag(state.notes_active_tag.clone().into());
    ui.set_count_all(count_all);
    ui.set_count_today(count_today);
    ui.set_count_upcoming(count_upcoming);
    ui.set_count_stickies(count_stickies);
    ui.set_count_notes(0);
    ui.set_count_completed(count_completed);

    let list_rows: Vec<TaskListRow> = state
        .library
        .task_lists
        .iter()
        .map(|l| {
            let count = state.library.tasks.iter().filter(|t| !t.archived && t.list_id == l.id).count() as i32;
            TaskListRow { id: l.id.clone().into(), name: l.name.clone().into(), color_idx: l.color_idx, count }
        })
        .collect();
    ui.set_task_lists(ModelRc::new(VecModel::from(list_rows)));

    let tag_rows: Vec<TagRow> = state
        .library
        .tags
        .iter()
        .map(|tg| {
            let count = state.library.tasks.iter().filter(|t| !t.archived && t.tags.iter().any(|x| x == tg)).count() as i32;
            TagRow { name: tg.clone().into(), count }
        })
        .collect();
    ui.set_tags_list(ModelRc::new(VecModel::from(tag_rows)));

    let list_lookup: HashMap<&str, (&str, i32)> = state.library.task_lists.iter().map(|l| (l.id.as_str(), (l.name.as_str(), l.color_idx))).collect();

    let mut filtered_tasks: Vec<&TaskItem> = state
        .library
        .tasks
        .iter()
        .filter(|t| match state.notes_view_mode {
            1 => !t.archived && t.due_date == today,
            2 => !t.archived && !t.due_date.is_empty() && t.due_date.as_str() > today.as_str(),
            5 => t.archived || t.done,
            6 => !t.archived && t.list_id == state.notes_active_list_id,
            7 => !t.archived && t.tags.iter().any(|x| x == &state.notes_active_tag),
            _ => !t.archived,
        })
        .collect();
    filtered_tasks.sort_by_key(|t| (t.done, t.due_date.is_empty(), t.due_date.as_str(), -t.updated));

    let task_rows: Vec<TaskRow> = filtered_tasks
        .into_iter()
        .map(|t| {
            let (due_label, due_overdue, due_today) = format_due_label(&t.due_date, &today, &tomorrow);
            let due_date_short = format_due_short(&t.due_date);
            let (list_name, list_color_idx) = list_lookup.get(t.list_id.as_str()).copied().unwrap_or(("", 0));
            let subtask_done = t.subtasks.iter().filter(|s| s.done).count() as i32;
            let subtask_total = t.subtasks.len() as i32;
            let tags_vec: Vec<slint::SharedString> = t.tags.iter().map(|x| x.clone().into()).collect();
            let subtasks_vec: Vec<SubTaskRow> =
                t.subtasks.iter().map(|s| SubTaskRow { id: s.id.clone().into(), text: s.text.clone().into(), done: s.done }).collect();
            TaskRow {
                id: t.id.clone().into(),
                title: t.title.clone().into(),
                description: t.description.clone().into(),
                done: t.done,
                archived: t.archived,
                list_id: t.list_id.clone().into(),
                list_name: list_name.into(),
                list_color_idx,
                due_label: due_label.into(),
                due_date_short: due_date_short.into(),
                due_overdue,
                due_today,
                tags: ModelRc::new(VecModel::from(tags_vec)),
                subtasks: ModelRc::new(VecModel::from(subtasks_vec)),
                subtask_done,
                subtask_total,
            }
        })
        .collect();
    let task_count = task_rows.len() as i32;
    ui.set_tasks(ModelRc::new(VecModel::from(task_rows)));

    let stickies: Vec<NoteListItem> = state
        .library
        .notes
        .iter()
        .filter(|n| n.kind == NoteKind::Text)
        .map(|n| NoteListItem {
            id: n.id.clone().into(),
            title: n.title.clone().into(),
            summary: n.summary().into(),
            body: n.body.clone().into(),
            date_label: format_date_ms(n.updated).into(),
            is_list: false,
            is_sticky: true,
            pinned: n.pinned,
            tone: n.tone,
        })
        .collect();
    let stickies_len = stickies.len() as i32;
    ui.set_sticky_notes(ModelRc::new(VecModel::from(stickies)));
    ui.set_text_notes(ModelRc::new(VecModel::from(Vec::<NoteListItem>::new())));

    let (title, count) = match state.notes_view_mode {
        1 => ("Today".to_string(), task_count),
        2 => ("Upcoming".to_string(), task_count),
        3 | 4 => ("Sticky Wall".to_string(), stickies_len),
        5 => ("Completed".to_string(), task_count),
        6 => {
            let name =
                state.library.task_lists.iter().find(|l| l.id == state.notes_active_list_id).map(|l| l.name.clone()).unwrap_or_else(|| "List".into());
            (name, task_count)
        }
        7 => (format!("#{}", state.notes_active_tag), task_count),
        _ => ("All Tasks".to_string(), task_count),
    };
    ui.set_notes_view_title(title.into());
    ui.set_notes_view_count(count);
}

fn sync_active_task_collections(ui: &MainWindow, state: &AppState) {
    if state.inspector_kind != 1 {
        return;
    }
    let Some(tid) = state.active_task_id.as_deref() else {
        return;
    };
    let Some(task) = state.library.tasks.iter().find(|t| t.id == tid) else {
        return;
    };
    ui.set_active_task_done(task.done);
    ui.set_active_task_archived(task.archived);

    let tag_rows: Vec<TagChipRow> =
        state.library.tags.iter().map(|tg| TagChipRow { name: tg.clone().into(), selected: task.tags.iter().any(|x| x == tg) }).collect();
    ui.set_active_task_tag_rows(ModelRc::new(VecModel::from(tag_rows)));

    let subtasks: Vec<SubTaskRow> =
        task.subtasks.iter().map(|s| SubTaskRow { id: s.id.clone().into(), text: s.text.clone().into(), done: s.done }).collect();
    ui.set_active_subtasks(ModelRc::new(VecModel::from(subtasks)));
}

fn sync_inspector(ui: &MainWindow, state: &AppState) {
    match state.inspector_kind {
        1 => {
            let Some(tid) = state.active_task_id.as_deref() else {
                ui.set_inspector_kind(0);
                ui.set_active_note_id("".into());
                return;
            };
            let Some(task) = state.library.tasks.iter().find(|t| t.id == tid) else {
                ui.set_inspector_kind(0);
                ui.set_active_note_id("".into());
                return;
            };
            ui.set_inspector_kind(1);
            ui.set_active_note_id(task.id.clone().into());
            ui.set_active_note_title(task.title.clone().into());
            ui.set_active_note_body(task.description.clone().into());
            ui.set_active_note_dirty(false);
            ui.set_active_task_done(task.done);
            ui.set_active_task_archived(task.archived);
            ui.set_active_task_list_id(task.list_id.clone().into());
            ui.set_active_task_due(task.due_date.clone().into());

            let tag_rows: Vec<TagChipRow> =
                state.library.tags.iter().map(|tg| TagChipRow { name: tg.clone().into(), selected: task.tags.iter().any(|x| x == tg) }).collect();
            ui.set_active_task_tag_rows(ModelRc::new(VecModel::from(tag_rows)));

            let subtasks: Vec<SubTaskRow> =
                task.subtasks.iter().map(|s| SubTaskRow { id: s.id.clone().into(), text: s.text.clone().into(), done: s.done }).collect();
            ui.set_active_subtasks(ModelRc::new(VecModel::from(subtasks)));
        }
        2 => {
            let Some(nid) = state.active_note_id.as_deref() else {
                ui.set_inspector_kind(0);
                ui.set_active_note_id("".into());
                return;
            };
            let Some(note) = state.library.notes.iter().find(|n| n.id == nid) else {
                ui.set_inspector_kind(0);
                ui.set_active_note_id("".into());
                return;
            };
            ui.set_inspector_kind(2);
            ui.set_active_note_id(note.id.clone().into());
            ui.set_active_note_title(note.title.clone().into());
            ui.set_active_note_body(note.body.clone().into());
            ui.set_active_note_dirty(false);
            ui.set_active_note_is_sticky(note.is_sticky);
            ui.set_active_note_pinned(note.pinned);
            ui.set_active_note_tone(note.tone);
        }
        _ => {
            ui.set_inspector_kind(0);
            ui.set_active_note_id("".into());
            ui.set_active_note_dirty(false);
        }
    }
}

fn sync_open_docs(ui: &MainWindow, state: &AppState) {
    let rows: Vec<OpenDocTabRow> = state
        .open_docs
        .iter()
        .enumerate()
        .map(|(i, tab)| OpenDocTabRow {
            index: i as i32,
            name: tab.info.name.clone().into(),
            kind: file_kind_badge(&tab.info.name).into(),
            dirty: tab.info.dirty,
            active: state.active_doc_idx == Some(i),
            closing: tab.closing,
        })
        .collect();
    ui.set_open_docs(ModelRc::new(VecModel::from(rows)));
}

fn save_active_doc_snapshot(ui: &MainWindow, state: &mut AppState) {
    let Some(idx) = state.active_doc_idx else {
        return;
    };
    let Some(tab) = state.open_docs.get_mut(idx) else {
        return;
    };
    if let Some(info) = state.active_doc.clone() {
        tab.info = info;
    }
    if let Some(path) = state.active_doc_path.clone() {
        tab.path = path;
    }
    tab.pages = state.doc_pages.clone();
    tab.outline = state.doc_outline.clone();
    tab.comments = state.doc_comments.clone();
    tab.sheets = state.sheets.clone();
    tab.active_sheet = state.active_sheet;
    tab.selected_row = state.selected_row;
    tab.selected_col = state.selected_col;
    tab.sheet_view = state.sheet_view.clone();
    tab.current_page = state.current_page;
    tab.zoom_pct = state.zoom_pct;
    tab.zoom_f = state.zoom_f;
    tab.scroll_x = ui.get_doc_content_x();
    tab.scroll_y = ui.get_doc_content_y();
    tab.view_mode = state.view_mode;
    tab.search_query = state.search_query.clone();
    tab.search_hits = state.search_hits.clone();
    tab.active_hit_idx = state.active_hit_idx;
    tab.last_page_text = state.last_page_text.clone();
    tab.last_slide_notes = ui.get_slide_notes().to_string();
    tab.word_page_rotations = state.word_page_rotations.clone();
    tab.deck_session = state.deck_session.clone();
    tab.dirty = ui.get_doc_dirty();
    if state.settings.remember_last_page {
        let path = tab.path.clone();
        let page = state.current_page;
        if let Some(rec) = state.library.recents.iter_mut().find(|r| r.path == path) {
            rec.last_page = page;
        }
    }
}

fn apply_settings_to_ui(ui: &MainWindow, settings: &AppSettings) {
    let dark = resolve_dark(settings.theme);
    ui.set_dark_mode(dark);
    ui.set_theme_choice(settings.theme.as_index());
    ui.set_clean_appearance(settings.clean_appearance);
    ui.set_glass_intensity(settings.glass_intensity.clamp(0, 2));
    ui.set_reduce_motion(settings.reduce_motion);
    ui.set_ui_scale_pct(settings.ui_scale_pct.clamp(90, 125));
    ui.set_toolbar_labels(settings.toolbar_labels);
    ui.set_system_font(settings.system_font);
    ui.set_reading_night_mode(settings.reading_night_mode);
    ui.set_remember_last_page(settings.remember_last_page);
    ui.set_default_zoom_pct(settings.default_zoom_pct.clamp(MIN_ZOOM_PCT, MAX_ZOOM_PCT));
    ui.set_highlight_color_idx(settings.default_highlight_color_idx.clamp(0, 5));
    ui.set_confirm_unsaved_close(settings.confirm_unsaved_close);
    ui.set_recents_limit(settings.recents_limit.clamp(10, 80));
    ui.set_sidebar_collapsed(settings.sidebar_collapsed);
    ui.set_reader_dark_canvas(settings.reader_dark_canvas);
}

#[allow(clippy::too_many_arguments)]
fn finalize_close_open_doc(u: &MainWindow, s: &mut AppState, eng: &Arc<EngineBridge>, w: &Arc<WorkerPool>, pos: usize) {
    if pos >= s.open_docs.len() {
        return;
    }
    let closed = s.open_docs.remove(pos);
    w.set_deck_pres(closed.info.id, None);
    let _ = eng.close(closed.info.id, true);
    s.page_cache.clear_doc(closed.info.id);
    if let Some(cur) = s.active_doc_idx {
        if pos < cur {
            s.active_doc_idx = Some(cur - 1);
        } else if pos == cur {
            s.active_doc_idx = None;
        }
    }
    if let Some(pending) = s.pending_close_doc_idx {
        if pos < pending {
            s.pending_close_doc_idx = Some(pending - 1);
        } else if pos == pending {
            s.pending_close_doc_idx = None;
        }
    }
    sync_open_docs(u, s);
}

#[allow(clippy::too_many_arguments)]
fn begin_close_open_doc(
    st: &Rc<RefCell<AppState>>,
    u: &MainWindow,
    eng: &Arc<EngineBridge>,
    w: &Arc<WorkerPool>,
    rc: &Arc<AtomicU64>,
    i: usize,
) {
    let mut s = st.borrow_mut();
    if i >= s.open_docs.len() || s.open_docs[i].closing {
        return;
    }
    let motion_scale = if s.settings.reduce_motion { 0.0 } else { u.get_motion_intensity().max(0.0) };
    if motion_scale <= 0.0 {
        close_open_doc_confirmed(u, &mut s, eng, w, rc, i);
        return;
    }
    if s.settings.remember_last_page {
        let page = if s.active_doc_idx == Some(i) { s.current_page } else { s.open_docs[i].current_page };
        let path = s.open_docs[i].path.clone();
        if let Some(rec) = s.library.recents.iter_mut().find(|r| r.path == path) {
            rec.last_page = page;
        }
        let _ = s.paths.save_library(&s.library);
    }
    let doc_id = s.open_docs[i].info.id;
    let doc_name = s.open_docs[i].info.name.clone();
    s.open_docs[i].closing = true;
    let weak_pm = u.as_weak();
    let _ = slint::invoke_from_event_loop(move || {
        if let Some(win) = weak_pm.upgrade() {
            win.set_page_manager_open(false);
        }
    });

    if s.active_doc_idx == Some(i) {
        let next_active = s
            .open_docs
            .iter()
            .enumerate()
            .filter(|(idx, t)| *idx != i && !t.closing)
            .map(|(idx, _)| idx)
            .find(|&idx| idx > i)
            .or_else(|| {
                s.open_docs
                    .iter()
                    .enumerate()
                    .rev()
                    .filter(|(idx, t)| *idx != i && !t.closing)
                    .map(|(idx, _)| idx)
                    .next()
            });
        if let Some(next_idx) = next_active {
            s.active_doc_idx = Some(next_idx);
            activate_doc_tab(u, &mut s, next_idx, w, rc);
        } else {
            s.active_doc_idx = None;
            s.active_doc = None;
            s.active_doc_path = None;
            s.doc_pages.clear();
            s.word_page_rotations.clear();
            s.deck_session = None;
            s.doc_outline.clear();
            s.doc_comments.clear();
            s.search_hits.clear();
            s.search_query.clear();
            s.active_hit_idx = -1;
            s.last_visible_key = None;
            s.sheet_view = SheetViewState::default();
            sync_vec_model(&s.grid_cols_model, Vec::new());
            sync_vec_model(&s.grid_rows_model, Vec::new());
            sync_vec_model(&s.grid_cells_model, Vec::new());
            u.set_sheet_editing(false);
            u.set_sheet_stats_text("".into());
            u.set_doc_open(false);
            u.set_doc_name("".into());
            u.set_visible_pages(ModelRc::new(VecModel::from(Vec::<PageSliceData>::new())));
            u.set_search_hits(ModelRc::new(VecModel::from(Vec::<SearchHitRow>::new())));
            u.set_outline(ModelRc::new(VecModel::from(Vec::<OutlineRow>::new())));
            u.set_comments(ModelRc::new(VecModel::from(Vec::<CommentRow>::new())));
            sync_open_docs(u, &s);
            if u.get_active_tab() == 1 {
                let weak_tab = u.as_weak();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(win) = weak_tab.upgrade() {
                        if win.get_active_tab() == 1 && !win.get_doc_open() {
                            win.set_active_tab(0);
                        }
                    }
                });
            }
        }
    } else {
        sync_open_docs(u, &s);
    }
    show_toast(u, &mut s, format!("Closed {doc_name}"), false);

    let delay_ms = (200.0 * motion_scale).round().max(1.0) as u64;
    let timer = Timer::default();
    let st_c = st.clone();
    let eng_c = eng.clone();
    let w_c = w.clone();
    let ui_w = u.as_weak();
    timer.start(TimerMode::SingleShot, Duration::from_millis(delay_ms), move || {
        let Some(win) = ui_w.upgrade() else { return };
        let mut s = st_c.borrow_mut();
        s.closing_timers.remove(&doc_id);
        if let Some(pos) = s.open_docs.iter().position(|t| t.info.id == doc_id && t.closing) {
            finalize_close_open_doc(&win, &mut s, &eng_c, &w_c, pos);
        }
    });
    s.closing_timers.insert(doc_id, timer);
}

#[allow(clippy::too_many_arguments)]
fn close_open_doc_confirmed(u: &MainWindow, s: &mut AppState, eng: &Arc<EngineBridge>, w: &Arc<WorkerPool>, rc: &Arc<AtomicU64>, i: usize) {
    if i >= s.open_docs.len() {
        return;
    }
    if s.settings.remember_last_page {
        if let Some(tab) = s.open_docs.get(i) {
            let page = if s.active_doc_idx == Some(i) { s.current_page } else { tab.current_page };
            let path = tab.path.clone();
            if let Some(rec) = s.library.recents.iter_mut().find(|r| r.path == path) {
                rec.last_page = page;
            }
            let _ = s.paths.save_library(&s.library);
        }
    }
    let closed = s.open_docs.remove(i);
    w.set_deck_pres(closed.info.id, None);
    let _ = eng.close(closed.info.id, true);
    s.page_cache.clear_doc(closed.info.id);
    let weak_pm = u.as_weak();
    let _ = slint::invoke_from_event_loop(move || {
        if let Some(w) = weak_pm.upgrade() {
            w.set_page_manager_open(false);
        }
    });

    if s.open_docs.is_empty() {
        s.active_doc_idx = None;
        s.active_doc = None;
        s.active_doc_path = None;
        s.doc_pages.clear();
        s.word_page_rotations.clear();
        s.deck_session = None;
        s.doc_outline.clear();
        s.doc_comments.clear();
        s.search_hits.clear();
        s.search_query.clear();
        s.active_hit_idx = -1;
        s.last_visible_key = None;
        s.sheet_view = SheetViewState::default();
        sync_vec_model(&s.grid_cols_model, Vec::new());
        sync_vec_model(&s.grid_rows_model, Vec::new());
        sync_vec_model(&s.grid_cells_model, Vec::new());
        u.set_sheet_editing(false);
        u.set_sheet_stats_text("".into());
        u.set_doc_open(false);
        u.set_doc_name("".into());
        u.set_visible_pages(ModelRc::new(VecModel::from(Vec::<PageSliceData>::new())));
        u.set_search_hits(ModelRc::new(VecModel::from(Vec::<SearchHitRow>::new())));
        u.set_outline(ModelRc::new(VecModel::from(Vec::<OutlineRow>::new())));
        u.set_comments(ModelRc::new(VecModel::from(Vec::<CommentRow>::new())));
        sync_open_docs(u, s);
        if u.get_active_tab() == 1 {
            let weak_tab = u.as_weak();
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(w) = weak_tab.upgrade() {
                    if w.get_active_tab() == 1 && !w.get_doc_open() {
                        w.set_active_tab(0);
                    }
                }
            });
        }
    } else {
        let prev_active = s.active_doc_idx.unwrap_or(0);
        let next_active = if i == prev_active {
            i.min(s.open_docs.len() - 1)
        } else if i < prev_active {
            prev_active - 1
        } else {
            prev_active
        };
        s.active_doc_idx = Some(next_active);
        if i == prev_active {
            activate_doc_tab(u, s, next_active, w, rc);
        } else {
            sync_open_docs(u, s);
        }
    }
    show_toast(u, s, format!("Closed {}", closed.info.name), false);
}

fn search_hit_rows(hits: &[SearchHit]) -> Vec<SearchHitRow> {
    hits.iter()
        .map(|h| {
            let r = &h.rects;
            SearchHitRow {
                page: h.range.page as i32,
                context: h.context.clone().into(),
                x0: r.first().copied().unwrap_or(0.0),
                y0: r.get(1).copied().unwrap_or(0.0),
                x1: r.get(2).copied().unwrap_or(0.0),
                y1: r.get(3).copied().unwrap_or(0.0),
            }
        })
        .collect()
}

fn install_crash_hook(data_dir: &std::path::Path) {
    let crash_path = data_dir.join("crash.log");
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        use std::io::Write;
        let ts = chrono::Local::now().to_rfc3339();
        let thread = std::thread::current();
        let thread_name = thread.name().unwrap_or("unnamed");
        let payload = if let Some(s) = info.payload().downcast_ref::<&str>() {
            (*s).to_string()
        } else if let Some(s) = info.payload().downcast_ref::<String>() {
            s.clone()
        } else {
            "non-string panic payload".to_string()
        };
        let location = info.location().map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column())).unwrap_or_else(|| "unknown".to_string());
        let bt = std::backtrace::Backtrace::force_capture();
        let entry = format!("\n=== CRASH {ts} (thread: {thread_name}) ===\nMessage: {payload}\nLocation: {location}\nBacktrace:\n{bt}\n");
        if let Some(parent) = crash_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&crash_path) {
            let _ = f.write_all(entry.as_bytes());
        }
        let _ = writeln!(std::io::stderr(), "{} panicked at {location}: {payload} (logged to {})", models::APP_NAME, crash_path.display());
        prev(info);
    }));
}

fn activate_doc_tab(ui: &MainWindow, state: &mut AppState, idx: usize, worker: &WorkerPool, req_counter: &AtomicU64) {
    if idx >= state.open_docs.len() {
        return;
    }
    let Some(tab) = state.open_docs.get(idx) else {
        return;
    };
    let tab_info = tab.info.clone();
    let tab_path = tab.path.clone();
    let tab_pages = tab.pages.clone();
    let tab_outline = tab.outline.clone();
    let tab_comments = tab.comments.clone();
    let tab_sheets = tab.sheets.clone();
    let tab_active_sheet = tab.active_sheet;
    let tab_sel_row = tab.selected_row;
    let tab_sel_col = tab.selected_col;
    let tab_sheet_view = tab.sheet_view.clone();
    let tab_page = tab.current_page;
    let tab_zoom_pct = tab.zoom_pct;
    let tab_zoom_f = tab.zoom_f;
    let tab_sx = tab.scroll_x;
    let tab_sy = tab.scroll_y;
    let tab_vm = tab.view_mode;
    let tab_sq = tab.search_query.clone();
    let tab_hits = tab.search_hits.clone();
    let tab_active_hit = tab.active_hit_idx;
    let tab_text = tab.last_page_text.clone();
    let tab_notes = tab.last_slide_notes.clone();
    let tab_word_rots = tab.word_page_rotations.clone();
    let tab_deck = tab.deck_session.clone();

    state.settle_render_timer.stop();
    state.zoom_settling = false;
    state.scroll_active = false;
    state.scroll_timer.stop();
    state.active_doc_idx = Some(idx);
    state.last_visible_key = None;

    state.active_doc = Some(tab_info.clone());
    state.active_doc_path = Some(tab_path);
    state.doc_pages = tab_pages;
    state.word_page_rotations = tab_word_rots;
    state.deck_session = tab_deck;
    state.doc_outline = tab_outline.clone();
    state.doc_comments = tab_comments.clone();
    state.sheets = tab_sheets.clone();
    state.active_sheet = tab_active_sheet;
    state.selected_row = tab_sel_row;
    state.selected_col = tab_sel_col;
    state.sheet_view = tab_sheet_view;
    state.sheet_view.editing = false;
    state.sheet_view.formula_dirty = false;
    state.sheet_view.selecting = false;
    state.sheet_view.last_window = None;
    ui.set_sheet_editing(false);
    state.current_page = tab_page;
    state.zoom_pct = tab_zoom_pct;
    state.zoom_f = tab_zoom_f;
    state.view_mode = tab_vm;
    state.search_query = tab_sq.clone();
    state.search_hits = tab_hits.clone();
    state.active_hit_idx = tab_active_hit;
    state.last_page_text = tab_text.clone();
    state.sel_page = None;
    state.sel_anchor_glyph = None;
    state.sel_end_glyph = None;
    state.sel_rects.clear();
    state.sel_text.clear();
    ui.set_has_text_selection(false);

    sync_doc_meta(ui, &tab_info);
    sync_outline_and_comments(ui, &tab_outline, &tab_comments);
    sync_open_docs(ui, state);
    if tab_info.kind == DocumentKind::Slides {
        sync_slide_thumbs(ui, state);
    }

    ui.set_view_mode(tab_vm);
    ui.set_zoom_pct(tab_zoom_pct);
    ui.set_current_page(tab_page as i32);
    ui.set_doc_page_size(format_page_size(state.doc_pages.get(tab_page as usize)).into());
    ui.set_search_query(tab_sq.into());
    ui.set_search_hits(ModelRc::new(VecModel::from(search_hit_rows(&tab_hits))));
    ui.set_active_hit_idx(tab_active_hit);
    ui.set_page_text(tab_text.into());
    ui.set_slide_notes(tab_notes.into());
    let weak_tab = ui.as_weak();
    let _ = slint::invoke_from_event_loop(move || {
        if let Some(w) = weak_tab.upgrade() {
            if w.get_doc_open() {
                w.set_active_tab(1);
            }
        }
    });

    let sheet_tabs: Vec<SheetTabRow> =
        tab_sheets.iter().enumerate().map(|(i, s)| SheetTabRow { index: i as i32, name: s.name.clone().into() }).collect();
    ui.set_sheet_tabs(ModelRc::new(VecModel::from(sheet_tabs)));
    ui.set_active_sheet(tab_active_sheet as i32);

    recompute_layout(ui, state);
    set_scroll_instant(ui, state, tab_sx, tab_sy);
    sync_visible_slices(ui, state, true);
    reveal_pill(ui, state);
    dispatch_visible_renders(ui, state, worker, req_counter);
}

fn sync_page_manager(ui: &MainWindow, state: &mut AppState) {
    let Some(doc_id) = state.active_doc.as_ref().map(|d| d.id) else {
        ui.set_page_manager_items(ModelRc::new(VecModel::from(Vec::<PageManagerItem>::new())));
        ui.set_page_manager_selected_count(0);
        return;
    };
    let mut selected_count = 0i32;
    let items: Vec<PageManagerItem> = state
        .doc_pages
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let idx = i as u32;
            let selected = state.page_manager_selected.contains(&idx);
            if selected {
                selected_count += 1;
            }
            let thumb = state.page_cache.best_image(doc_id, idx, 100);
            PageManagerItem { index: i as i32, label: p.label.clone().into(), selected, has_thumb: thumb.is_some(), thumb: thumb.unwrap_or_default() }
        })
        .collect();
    ui.set_page_manager_items(ModelRc::new(VecModel::from(items)));
    ui.set_page_manager_selected_count(selected_count);
}

fn sync_slide_thumbs(ui: &MainWindow, state: &mut AppState) {
    let Some(doc) = state.active_doc.as_ref() else {
        ui.set_slide_thumbs(ModelRc::new(VecModel::from(Vec::<SlideThumbRow>::new())));
        return;
    };
    if doc.kind != DocumentKind::Slides {
        ui.set_slide_thumbs(ModelRc::new(VecModel::from(Vec::<SlideThumbRow>::new())));
        return;
    }
    let doc_id = doc.id;
    let rows: Vec<SlideThumbRow> = state
        .doc_pages
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let idx = i as u32;
            let thumb = state.page_cache.best_image(doc_id, idx, 50);
            SlideThumbRow { index: i as i32, label: p.label.clone().into(), has_thumb: thumb.is_some(), thumb: thumb.unwrap_or_default() }
        })
        .collect();
    ui.set_slide_thumbs(ModelRc::new(VecModel::from(rows)));
}

fn dispatch_slide_thumbs(state: &mut AppState, worker: &WorkerPool, req_counter: &AtomicU64) {
    let Some(doc) = state.active_doc.as_ref() else { return };
    if doc.kind != DocumentKind::Slides {
        return;
    }
    let doc_id = doc.id;
    let epoch = worker.bump_render_epoch();
    for (i, p) in state.doc_pages.iter().enumerate() {
        let idx = i as u32;
        if state.page_cache.has_exact(doc_id, idx, 50) || state.page_cache.has_exact(doc_id, idx, 100) {
            continue;
        }
        let scale = raster_scale_for_page(50, p.width, p.height).min(0.45);
        let req_id = req_counter.fetch_add(1, Ordering::Relaxed) + 1;
        worker.send(WorkerJob::RenderPage {
            doc_id,
            page: idx,
            scale,
            zoom_bucket: 50,
            request_id: req_id,
            epoch,
            kind: DocumentKind::Slides,
            rotation_deg: 0,
        });
    }
}

fn reveal_present_pill(ui: &MainWindow, state: &mut AppState) {
    ui.set_present_pill_visible(true);
    if state.present_pill_hovered {
        state.present_hide_timer.stop();
        return;
    }
    let weak = ui.as_weak();
    state.present_hide_timer.start(TimerMode::SingleShot, Duration::from_millis(2000), move || {
        if let Some(w) = weak.upgrade() {
            UI_CTX.with(|slot| {
                if let Some(ctx) = slot.borrow().as_ref() {
                    if ctx.state.borrow().present_pill_hovered {
                        return;
                    }
                }
                w.set_present_pill_visible(false);
            });
        }
    });
}

fn sync_present_slide(ui: &MainWindow, state: &mut AppState, worker: &WorkerPool, req_counter: &AtomicU64) {
    let Some(doc) = state.active_doc.as_ref() else { return };
    if doc.kind != DocumentKind::Slides || state.doc_pages.is_empty() {
        return;
    }
    let doc_id = doc.id;
    let slide = state.current_page.min(state.doc_pages.len() as u32 - 1);
    state.current_page = slide;
    ui.set_current_page(slide as i32);

    // Show best cached bitmap immediately while crisp fullscreen render runs in background
    let best = state.page_cache.best_image(doc_id, slide, 200);
    ui.set_present_has_image(best.is_some());
    if let Some(img) = best {
        ui.set_present_image(img);
    }

    let epoch = worker.bump_render_epoch();
    let mut targets = vec![slide];
    if slide + 1 < state.doc_pages.len() as u32 {
        targets.push(slide + 1);
    }
    if slide > 0 {
        targets.push(slide - 1);
    }
    let vw = state.last_viewport_w.max(1280.0);
    let vh = state.last_viewport_h.max(720.0);
    for t in targets {
        let Some(p) = state.doc_pages.get(t as usize) else {
            continue;
        };
        let fit_scale = (vw / p.width.max(1.0)).min(vh / p.height.max(1.0));
        let scale = (fit_scale * 1.35).clamp(1.0, 4.0);
        let bucket = 200;
        if state.page_cache.has_exact(doc_id, t, bucket) {
            continue;
        }
        let req_id = req_counter.fetch_add(1, Ordering::Relaxed) + 1;
        worker.send(WorkerJob::RenderPage {
            doc_id,
            page: t,
            scale,
            zoom_bucket: bucket,
            request_id: req_id,
            epoch,
            kind: DocumentKind::Slides,
            rotation_deg: 0,
        });
    }
}

fn doc_preferred_folder(state: &AppState) -> Option<PathBuf> {
    state.active_doc_path.as_deref().and_then(|p| std::path::Path::new(p).parent()).filter(|d| d.is_dir()).map(|d| d.to_path_buf())
}

fn doc_stem(name: &str) -> String {
    std::path::Path::new(name).file_stem().map(|n| n.to_string_lossy().into_owned()).filter(|s| !s.is_empty()).unwrap_or_else(|| name.to_string())
}

fn format_page_size(page: Option<&artefact::PageInfo>) -> String {
    match page {
        Some(p) if p.width > 0.0 && p.height > 0.0 => {
            format!("{:.0} × {:.0} pt ({:.1} × {:.1} in)", p.width, p.height, p.width / 72.0, p.height / 72.0)
        }
        _ => String::new(),
    }
}

fn sync_doc_meta(ui: &MainWindow, info: &DocumentInfo) {
    ui.set_doc_open(true);
    ui.set_doc_name(info.name.clone().into());
    ui.set_doc_path(info.path.clone().unwrap_or_default().into());
    ui.set_doc_kind(file_kind_badge(&info.name).into());
    ui.set_doc_kind_id(kind_id(info.kind));
    ui.set_doc_dirty(info.dirty);
    ui.set_can_undo(info.undo.is_some());
    ui.set_can_redo(info.redo.is_some());
    ui.set_doc_title(info.title.clone().unwrap_or_default().into());
    ui.set_doc_author(info.author.clone().unwrap_or_default().into());
    ui.set_doc_size(format_size(info.file_size).into());
    let cur_idx = ui.get_current_page().max(0) as usize;
    ui.set_doc_page_size(format_page_size(info.pages.get(cur_idx).or_else(|| info.pages.first())).into());
    ui.set_doc_version(info.pdf_version.clone().into());
    ui.set_doc_encrypted(info.encrypted);
    ui.set_page_count(info.pages.len() as i32);
}

fn sync_outline_and_comments(ui: &MainWindow, outline: &[artefact::OutlineEntry], comments: &[artefact::CommentInfo]) {
    let ol: Vec<OutlineRow> = outline
        .iter()
        .map(|e| OutlineRow { title: e.title.clone().into(), level: e.level as i32, page: e.page.map(|p| p as i32).unwrap_or(-1) })
        .collect();
    ui.set_outline(ModelRc::new(VecModel::from(ol)));

    let cm: Vec<CommentRow> = comments
        .iter()
        .map(|c| CommentRow {
            page: c.page as i32,
            index: c.index as i32,
            kind: c.kind.clone().into(),
            author: c.author.clone().unwrap_or_default().into(),
            contents: c.contents.clone().unwrap_or_default().into(),
        })
        .collect();
    ui.set_comments(ModelRc::new(VecModel::from(cm)));
}

fn reveal_thumb(ui: &MainWindow, state: &mut AppState) {
    ui.set_thumb_visible(true);
    if state.thumb_dragging || state.thumb_hovered {
        state.thumb_hide_timer.stop();
        return;
    }
    let weak = ui.as_weak();
    state.thumb_hide_timer.start(TimerMode::SingleShot, Duration::from_millis(1500), move || {
        if let Some(w) = weak.upgrade() {
            UI_CTX.with(|slot| {
                if let Some(ctx) = slot.borrow().as_ref() {
                    let s = ctx.state.borrow();
                    if s.thumb_dragging || s.thumb_hovered {
                        return;
                    }
                }
                w.set_thumb_visible(false);
            });
        }
    });
}

fn page_heading(state: &AppState, page: u32) -> String {
    let default_label = {
        let prefix = if state.active_doc.as_ref().is_some_and(|d| d.kind == DocumentKind::Slides) { "Slide" } else { "Page" };
        format!("{prefix} {}", page + 1)
    };
    if let Some(entry) = state.doc_outline.iter().find(|e| e.page == Some(page) && !e.title.trim().is_empty()) {
        return entry.title.trim().chars().take(46).collect();
    }
    let Some(doc_id) = state.active_doc.as_ref().map(|d| d.id) else {
        return default_label;
    };
    if let Some(txt) = state.page_cache.page_text(doc_id, page) {
        if let Some(line) = txt.lines().map(str::trim).find(|l| l.len() >= 3 && l.chars().any(char::is_alphabetic)) {
            let trimmed: String = line.chars().take(44).collect();
            return if line.chars().count() > 44 { format!("{trimmed}…") } else { trimmed };
        }
    }
    default_label
}

fn sync_thumb_preview(ui: &MainWindow, state: &mut AppState, page: u32) {
    let page = if state.doc_pages.is_empty() { 0 } else { page.min(state.doc_pages.len() as u32 - 1) };
    ui.set_thumb_preview_page(page as i32);
    let title = page_heading(state, page);
    ui.set_thumb_preview_title(title.into());
    if let Some(doc_id) = state.active_doc.as_ref().map(|d| d.id) {
        let thumb = state.page_cache.best_image(doc_id, page, 50);
        ui.set_thumb_preview_has_image(thumb.is_some());
        if let Some(img) = thumb {
            ui.set_thumb_preview_image(img);
        }
    } else {
        ui.set_thumb_preview_has_image(false);
    }
}

fn reveal_pill(ui: &MainWindow, state: &mut AppState) {
    ui.set_pill_visible(true);
    if state.hud_hovered {
        state.pill_hide_timer.stop();
        return;
    }
    let weak = ui.as_weak();
    state.pill_hide_timer.start(TimerMode::SingleShot, Duration::from_millis(2500), move || {
        if let Some(w) = weak.upgrade() {
            UI_CTX.with(|slot| {
                if let Some(ctx) = slot.borrow().as_ref() {
                    if ctx.state.borrow().hud_hovered {
                        return;
                    }
                }
                w.set_pill_visible(false);
            });
        }
    });
}

fn active_pages_window(state: &AppState, vx: f32, vy: f32) -> (Vec<u32>, Vec<u32>) {
    let vw = state.last_viewport_w.max(100.0);
    let vh = state.last_viewport_h.max(100.0);
    let left = -vx;
    let top = -vy;
    let right = left + vw;
    let bottom = top + vh;
    let cx = left + vw * 0.5;
    let cy = top + vh * 0.5;

    let visible = state.layout.pages_in_rect(left, top, right, bottom, cx, cy);
    let pad_x = vw * 0.75;
    let pad_y = vh * 0.75;
    let buffered = state.layout.pages_in_rect(left - pad_x, top - pad_y, right + pad_x, bottom + pad_y, cx, cy);
    (visible, buffered)
}

fn sync_current_page_from_scroll(ui: &MainWindow, state: &mut AppState, vx: f32, vy: f32) {
    let horizontal = state.view_mode == 1;
    let cx = -vx + state.last_viewport_w.max(100.0) * 0.5;
    let cy = -vy + state.last_viewport_h.max(100.0) * 0.5;
    let Some(idx) = state.layout.nearest_page(cx, cy, horizontal) else {
        return;
    };
    let page = idx as u32;
    if page != state.current_page {
        state.current_page = page;
        ui.set_current_page(page as i32);
        ui.set_doc_page_size(format_page_size(state.doc_pages.get(page as usize)).into());
        if let Some(doc_id) = state.active_doc.as_ref().map(|d| d.id) {
            if let Some(txt) = state.page_cache.page_text(doc_id, page) {
                let s = txt.to_string();
                ui.set_page_text(s.clone().into());
                state.last_page_text = s;
            } else {
                ui.set_page_text("".into());
                state.last_page_text.clear();
            }
            if let Some(notes) = state.page_cache.slide_notes(doc_id, page) {
                ui.set_slide_notes(notes.into());
            } else {
                ui.set_slide_notes("".into());
            }
        }
    }
}

fn screen_to_page_pt(state: &AppState, vx: f32, vy: f32, sx: f32, sy: f32) -> Option<(u32, f32, f32)> {
    let cx = sx - vx;
    let cy = sy - vy;
    for r in &state.layout.pages {
        if cx >= r.x && cx <= r.x + r.w && cy >= r.y && cy <= r.y + r.h {
            let pinfo = state.doc_pages.get(r.index as usize)?;
            let px = ((cx - r.x) / r.w.max(1.0)) * pinfo.width.max(1.0);
            let py = ((cy - r.y) / r.h.max(1.0)) * pinfo.height.max(1.0);
            return Some((r.index, px, py));
        }
    }
    None
}

fn clear_selection(ui: &MainWindow, state: &mut AppState) {
    state.sel_page = None;
    state.sel_anchor_glyph = None;
    state.sel_end_glyph = None;
    state.sel_rects.clear();
    state.sel_text.clear();
    state.sel_word_anchor = None;
    state.sel_word_focus = None;
    ui.set_has_text_selection(false);
    sync_visible_slices(ui, state, true);
}

fn update_selection_rects(ui: &MainWindow, state: &mut AppState, engine: &EngineBridge) {
    let (Some(doc_id), Some(page), Some(g0), Some(g1)) =
        (state.active_doc.as_ref().map(|d| d.id), state.sel_page, state.sel_anchor_glyph, state.sel_end_glyph)
    else {
        return;
    };
    let (start, end) = if g0 <= g1 { (g0, g1.saturating_add(1)) } else { (g1, g0.saturating_add(1)) };
    let range = TextRange { page, start, end };
    let flat = engine.text_rects(doc_id, range).unwrap_or_default();
    let rects: Vec<[f32; 4]> = flat.chunks_exact(4).map(|c| [c[0], c[1], c[2], c[3]]).filter(|r| r[2] > r[0] && r[3] > r[1]).collect();
    let text = engine.text_of(doc_id, range).unwrap_or_default();
    state.sel_rects = rects;
    state.sel_text = text;
    ui.set_has_text_selection(!state.sel_rects.is_empty());
    sync_visible_slices(ui, state, true);
}

fn word_highlight_color(idx: i32) -> &'static str {
    match idx {
        1 => "brightGreen",
        2 => "turquoise",
        3 => "pink",
        4 => "darkYellow",
        5 => "violet",
        _ => "yellow",
    }
}

const HIGHLIGHT_ALPHA: u8 = 0x94; // ~58% opacity for PDF/Word/PPTX soft pastel highlights
const HIGHLIGHT_HEX: [&str; 6] = [
    "#F8D946", // Yellow
    "#5FE090", // Green
    "#6BB0F8", // Blue
    "#F284BF", // Pink
    "#FBB06C", // Orange
    "#BFA6FA", // Purple
];
const HIGHLIGHT_RGB: [(u8, u8, u8); 6] =
    [(0xF8, 0xD9, 0x46), (0x5F, 0xE0, 0x90), (0x6B, 0xB0, 0xF8), (0xF2, 0x84, 0xBF), (0xFB, 0xB0, 0x6C), (0xBF, 0xA6, 0xFA)];

fn highlight_color_hex(idx: i32) -> &'static str {
    HIGHLIGHT_HEX.get(idx as usize).copied().unwrap_or(HIGHLIGHT_HEX[0])
}

fn highlight_color_rgb(idx: i32) -> (u8, u8, u8) {
    HIGHLIGHT_RGB.get(idx as usize).copied().unwrap_or(HIGHLIGHT_RGB[0])
}

fn markup_overlay_color(idx: i32, kind: &str) -> slint::Color {
    match kind {
        "underline" => slint::Color::from_argb_u8(0xCC, 0x25, 0x63, 0xEB),
        "strikeout" => slint::Color::from_argb_u8(0xCC, 0xDC, 0x26, 0x26),
        _ => {
            let (r, g, b) = highlight_color_rgb(idx);
            slint::Color::from_argb_u8(HIGHLIGHT_ALPHA, r, g, b)
        }
    }
}

fn sync_deck_state(ui: &MainWindow, state: &mut AppState, worker: &WorkerPool, req_counter: &AtomicU64, keep_stale_page: Option<u32>) {
    let Some(ds) = state.deck_session.clone() else { return };
    let Some(mut info) = state.active_doc.clone() else { return };
    let doc_id = info.id;
    let new_pages = ds.page_infos();
    let count_changed = new_pages.len() != state.doc_pages.len();
    info.pages = new_pages.clone();
    info.dirty = ds.dirty;
    info.undo = ds.undo_label();
    info.redo = ds.redo_label();
    info.read_only_reason = None;
    info.allows_annotation = true;
    info.allows_assembly = true;

    worker.set_deck_pres(doc_id, Some(ds.pres()));
    state.doc_pages = new_pages.clone();
    state.active_doc = Some(info.clone());
    if !new_pages.is_empty() && state.current_page as usize >= new_pages.len() {
        state.current_page = (new_pages.len() - 1) as u32;
        ui.set_current_page(state.current_page as i32);
    }
    if let Some(idx) = state.active_doc_idx {
        if let Some(tab) = state.open_docs.get_mut(idx) {
            tab.info = info.clone();
            tab.pages = new_pages;
            tab.deck_session = Some(ds);
        }
    }
    if count_changed {
        state.page_cache.clear_doc(doc_id);
    } else if let Some(p) = keep_stale_page {
        state.page_cache.invalidate_keep_stale(doc_id, Some(p));
    } else {
        state.page_cache.clear_doc(doc_id);
    }
    sync_doc_meta(ui, &info);
    sync_open_docs(ui, state);
    ui.set_doc_page_size(format_page_size(state.doc_pages.get(state.current_page as usize)).into());
    recompute_layout(ui, state);
    sync_visible_slices(ui, state, true);
    if ui.get_slide_strip_open() {
        sync_slide_thumbs(ui, state);
    }
    if ui.get_page_manager_open() {
        sync_page_manager(ui, state);
    }
    dispatch_visible_renders(ui, state, worker, req_counter);
}

fn ink_color_hex(idx: i32) -> &'static str {
    match idx {
        1 => "#2563EB",
        2 => "#DC2626",
        3 => "#059669",
        4 => "#D97706",
        _ => "#172033",
    }
}

fn ink_color_slint(idx: i32) -> slint::Color {
    match idx {
        1 => slint::Color::from_rgb_u8(0x25, 0x63, 0xEB),
        2 => slint::Color::from_rgb_u8(0xDC, 0x26, 0x26),
        3 => slint::Color::from_rgb_u8(0x05, 0x96, 0x69),
        4 => slint::Color::from_rgb_u8(0xD9, 0x77, 0x06),
        _ => slint::Color::from_rgb_u8(0x17, 0x20, 0x33),
    }
}

fn ink_width_pt(idx: i32) -> f32 {
    match idx {
        0 => 1.5,
        2 => 4.5,
        _ => 2.5,
    }
}

fn pdf_text_color_hex(idx: i32) -> &'static str {
    match idx {
        1 => "#2563EB",
        2 => "#DC2626",
        3 => "#059669",
        4 => "#D97706",
        _ => "#172033",
    }
}

fn ink_stroke_to_svg(pts: &[[f32; 2]], sx: f32, sy: f32) -> String {
    let Some(first) = pts.first() else {
        return String::new();
    };
    let mut path = format!("M {:.1} {:.1}", first[0] * sx, first[1] * sy);
    for pt in pts.iter().skip(1) {
        path.push_str(&format!(" L {:.1} {:.1}", pt[0] * sx, pt[1] * sy));
    }
    path
}

fn sync_added_text_items(ui: &MainWindow, state: &mut AppState, engine: &EngineBridge) {
    let Some(doc) = state.active_doc.as_ref() else {
        state.added_texts.clear();
        ui.set_added_text_items(ModelRc::new(VecModel::from(Vec::<AddedTextRow>::new())));
        return;
    };
    if doc.kind != DocumentKind::Pdf {
        state.added_texts.clear();
        ui.set_added_text_items(ModelRc::new(VecModel::from(Vec::<AddedTextRow>::new())));
        return;
    }
    let items = engine.list_added_text(doc.id).unwrap_or_default();
    let cur = state.current_page;
    let rows: Vec<AddedTextRow> = items
        .iter()
        .filter(|it| it.page == cur)
        .map(|it| AddedTextRow {
            page: it.page as i32,
            index: it.index as i32,
            text: it.text.clone().into(),
            size: it.size.round() as i32,
            bold: it.bold,
            italic: it.italic,
        })
        .collect();
    state.added_texts = items;
    ui.set_added_text_items(ModelRc::new(VecModel::from(rows)));
}

fn sig_strokes_to_svg(strokes: &[Vec<[f32; 2]>]) -> String {
    let mut path = String::new();
    for s in strokes {
        if let Some(first) = s.first() {
            path.push_str(&format!("M {:.1} {:.1}", first[0] * 456.0, first[1] * 150.0));
            for pt in s.iter().skip(1) {
                path.push_str(&format!(" L {:.1} {:.1}", pt[0] * 456.0, pt[1] * 150.0));
            }
            path.push(' ');
        }
    }
    path
}

fn sig_placement_rect(pw: f32, ph: f32, placement: i32) -> [f32; 4] {
    let w = (pw * 0.28).clamp(130.0, 210.0);
    let h = 58.0_f32;
    let margin = 36.0_f32;
    let (x0, y0) = match placement {
        0 => (margin, (ph - h - margin).max(12.0)),
        1 => (((pw - w) * 0.5).max(12.0), (ph - h - margin).max(12.0)),
        3 => (((pw - w) * 0.5).max(12.0), ((ph - h) * 0.5).max(12.0)),
        _ => ((pw - w - margin).max(12.0), (ph - h - margin).max(12.0)),
    };
    [x0, y0, x0 + w, y0 + h]
}

fn sync_form_fields(ui: &MainWindow, state: &mut AppState, engine: &EngineBridge) {
    let Some(doc) = state.active_doc.as_ref() else {
        state.form_widgets.clear();
        ui.set_form_fields(ModelRc::new(VecModel::from(Vec::<FormFieldRow>::new())));
        ui.set_form_field_count(0);
        return;
    };
    if doc.kind != DocumentKind::Pdf {
        state.form_widgets.clear();
        ui.set_form_fields(ModelRc::new(VecModel::from(Vec::<FormFieldRow>::new())));
        ui.set_form_field_count(0);
        return;
    }
    let widgets = engine.widgets(doc.id).unwrap_or_default();
    let mut seen = HashSet::new();
    let mut rows = Vec::new();
    let mut cache = Vec::new();
    for w in widgets {
        if !seen.insert(w.field.clone()) {
            continue;
        }
        let val = w.value.unwrap_or_default();
        rows.push(FormFieldRow {
            name: w.field.clone().into(),
            kind: w.kind.clone().into(),
            page: w.page as i32,
            value: val.clone().into(),
            checked: w.on,
            read_only: w.read_only,
        });
        cache.push((w.field, w.kind, w.page, val, w.on, w.read_only));
    }
    let count = rows.len() as i32;
    state.form_widgets = cache;
    ui.set_form_fields(ModelRc::new(VecModel::from(rows)));
    ui.set_form_field_count(count);
}

fn sync_visible_slices(ui: &MainWindow, state: &mut AppState, force: bool) {
    let Some(doc) = state.active_doc.as_ref() else {
        ui.set_visible_pages(ModelRc::new(VecModel::from(Vec::<PageSliceData>::new())));
        state.last_visible_key = None;
        return;
    };
    if doc.kind == DocumentKind::Sheets {
        return;
    }
    let doc_id = doc.id;
    let vx = ui.get_doc_content_x();
    let vy = ui.get_doc_content_y();
    let (_, mut buffered) = active_pages_window(state, vx, vy);
    buffered.sort_unstable();
    let key = (doc_id, state.view_mode, (state.zoom_f * 10.0).round() as i32, buffered.clone());
    if !force && state.last_visible_key.as_ref() == Some(&key) {
        return;
    }
    let target_bucket = zoom_bucket(state.zoom_pct);
    let slices: Vec<PageSliceData> = buffered
        .iter()
        .filter_map(|&idx| {
            let r = state.layout.pages.get(idx as usize)?;
            let page_info = state.doc_pages.get(idx as usize);
            let (fallback_img, sharp_img) = state.page_cache.best_image_pair(doc_id, idx, target_bucket);
            let label = page_info.map(|p| p.label.clone()).unwrap_or_else(|| (idx + 1).to_string());
            // Compute pixel-accurate canvas highlight rectangles for search hits on this page
            let pw = page_info.map(|p| p.width.max(1.0)).unwrap_or(612.0);
            let ph = page_info.map(|p| p.height.max(1.0)).unwrap_or(792.0);
            let sx = r.w / pw;
            let sy = r.h / ph;
            let mut highlights = Vec::new();
            for (hidx, hit) in state.search_hits.iter().enumerate() {
                if hit.range.page != idx {
                    continue;
                }
                let is_active = hidx as i32 == state.active_hit_idx;
                for chunk in hit.rects.chunks_exact(4) {
                    let (x0, y0, x1, y1) = (chunk[0], chunk[1], chunk[2], chunk[3]);
                    if x1 > x0 && y1 > y0 {
                        highlights.push(HighlightRect {
                            x: x0 * sx,
                            y: y0 * sy,
                            width: ((x1 - x0) * sx).max(3.0),
                            height: ((y1 - y0) * sy).max(3.0),
                            is_active,
                        });
                    }
                }
            }
            let mut selections = Vec::new();
            if state.sel_page == Some(idx) {
                for rct in &state.sel_rects {
                    selections.push(HighlightRect {
                        x: rct[0] * sx,
                        y: rct[1] * sy,
                        width: ((rct[2] - rct[0]) * sx).max(2.0),
                        height: ((rct[3] - rct[1]) * sy).max(2.0),
                        is_active: true,
                    });
                }
            }
            let pending_markups: Vec<MarkupOverlayRect> = state
                .pending_markups
                .iter()
                .filter(|(d, p, _, _)| *d == doc_id && *p == idx)
                .map(|(_, _, rct, tint)| MarkupOverlayRect {
                    x: rct[0] * sx,
                    y: rct[1] * sy,
                    width: ((rct[2] - rct[0]) * sx).max(2.0),
                    height: ((rct[3] - rct[1]) * sy).max(1.5),
                    tint: *tint,
                })
                .collect();
            let (ink_preview, ink_preview_color, ink_preview_width) = if state.ink_page == Some(idx) && state.ink_stroke.len() >= 2 {
                let cidx = ui.get_ink_color_idx();
                let widx = ui.get_ink_width_idx();
                (ink_stroke_to_svg(&state.ink_stroke, sx, sy), ink_color_slint(cidx), (ink_width_pt(widx) * sx).max(1.5))
            } else {
                (String::new(), slint::Color::from_rgb_u8(0x17, 0x20, 0x33), 2.0)
            };
            Some(PageSliceData {
                index: idx as i32,
                x: r.x,
                y: r.y,
                width: r.w,
                height: r.h,
                has_image: fallback_img.is_some(),
                image: fallback_img.unwrap_or_default(),
                has_sharp_image: sharp_img.is_some(),
                sharp_image: sharp_img.unwrap_or_default(),
                label: label.into(),
                highlights: ModelRc::new(VecModel::from(highlights)),
                selections: ModelRc::new(VecModel::from(selections)),
                pending_markups: ModelRc::new(VecModel::from(pending_markups)),
                ink_preview: ink_preview.into(),
                ink_preview_color,
                ink_preview_width,
            })
        })
        .collect();
    state.last_visible_key = Some(key);
    let existing = ui.get_visible_pages();
    if let Some(model) = existing.as_any().downcast_ref::<VecModel<PageSliceData>>() {
        if model.row_count() == slices.len() && slices.iter().enumerate().all(|(i, s)| model.row_data(i).is_some_and(|cur| cur.index == s.index))
        {
            for (i, s) in slices.into_iter().enumerate() {
                model.set_row_data(i, s);
            }
            return;
        }
    }
    ui.set_visible_pages(ModelRc::new(VecModel::from(slices)));
}

fn recompute_layout(ui: &MainWindow, state: &mut AppState) {
    let horizontal = state.view_mode == 1;
    let fullscreen = ui.get_is_fullscreen();
    let vw = state.last_viewport_w.max(100.0);
    let vh = state.last_viewport_h.max(100.0);
    state.layout = compute_layout(&state.doc_pages, state.zoom_f, horizontal, vw, vh, fullscreen);
    state.scroll_min_x = state.layout.min_x(vw);
    state.scroll_min_y = state.layout.min_y(vh);
    ui.set_doc_content_w(state.layout.content_w);
    ui.set_doc_content_h(state.layout.content_h);
    let cx = ui.get_doc_content_x().clamp(state.scroll_min_x, 0.0);
    let cy = ui.get_doc_content_y().clamp(state.scroll_min_y, 0.0);
    ui.set_doc_content_x(cx);
    ui.set_doc_content_y(cy);
    state.scroll_last_x = cx;
    state.scroll_last_y = cy;
    state.scroll_target_x = cx;
    state.scroll_target_y = cy;
}

fn dispatch_visible_renders(ui: &MainWindow, state: &mut AppState, worker: &WorkerPool, req_counter: &AtomicU64) {
    let Some(doc) = state.active_doc.as_ref() else {
        return;
    };
    if doc.kind == DocumentKind::Sheets {
        let sv = &state.sheet_view;
        let vw = sv.viewport_w.max(120.0);
        let vh = sv.viewport_h.max(80.0);
        let r0 = (sv.scroll_y / SHEET_ROW_H).floor().max(0.0) as u32;
        let vis_r = ((vh / SHEET_ROW_H).ceil() as u32 + 4).min(80);
        let c0 = sv.col_at_x(sv.scroll_x);
        let vis_c = ((vw / SHEET_DEFAULT_COL_W).ceil() as u32 + 4).min(48);
        worker.send(WorkerJob::LoadSheet { doc_id: doc.id, sheet: state.active_sheet, row0: r0, rows: vis_r, col0: c0, cols: vis_c });
        return;
    }
    let doc_id = doc.id;
    let kind = doc.kind;
    let vx = ui.get_doc_content_x();
    let vy = ui.get_doc_content_y();
    let (visible, _) = active_pages_window(state, vx, vy);
    let target_bucket = zoom_bucket(state.zoom_pct);
    let page_count = state.doc_pages.len() as u32;
    let zoom_active = state.zoom_settling
        || state.pinch_active
        || {
            #[cfg(target_os = "windows")]
            {
                state.zoom_anim_active
            }
            #[cfg(not(target_os = "windows"))]
            {
                false
            }
        };

    // Build priority queue: visible pages (center-first). Prefetch ±2 neighbors only when
    // zoom has settled and zoom is at or below 200%.
    let mut queue = visible.clone();
    if !zoom_active && target_bucket <= 200 {
        if let (Some(&min_p), Some(&max_p)) = (visible.iter().min(), visible.iter().max()) {
            for off in 1..=2u32 {
                if let Some(next_p) = max_p.checked_add(off).filter(|&p| p < page_count) {
                    if !queue.contains(&next_p) {
                        queue.push(next_p);
                    }
                }
                if let Some(prev_p) = min_p.checked_sub(off) {
                    if !queue.contains(&prev_p) {
                        queue.push(prev_p);
                    }
                }
            }
        }
    }

    let epoch = worker.bump_render_epoch();
    state.page_cache.clear_in_flight();

    let mut missing_visible = false;
    for page in queue {
        if state.page_cache.has_exact(doc_id, page, target_bucket) {
            continue;
        }
        if !state.page_cache.mark_in_flight(doc_id, page, target_bucket) {
            continue;
        }
        if visible.contains(&page) {
            missing_visible = true;
        }
        let (pw, ph) = state.doc_pages.get(page as usize).map(|p| (p.width, p.height)).unwrap_or((612.0, 792.0));
        let scale = raster_scale_for_page(target_bucket, pw, ph);
        let req_id = req_counter.fetch_add(1, Ordering::Relaxed) + 1;
        let rotation_deg = doc_page_rotation(state, page);
        worker.send(WorkerJob::RenderPage { doc_id, page, scale, zoom_bucket: target_bucket, request_id: req_id, epoch, kind, rotation_deg });
    }
    ui.set_rendering(missing_visible);
    ui.set_current_page(state.current_page as i32);
    ui.set_zoom_pct(state.zoom_pct);
}

const ZOOM_SETTLE_DEBOUNCE_MS: u64 = 150;

fn cancel_renders_for_zoom(state: &mut AppState, worker: &WorkerPool) {
    state.zoom_settling = true;
    state.settle_render_timer.stop();
    state.page_cache.clear_in_flight();
    worker.bump_render_epoch();
}

fn schedule_visible_renders(
    ui_weak: &Weak<MainWindow>,
    state: &Rc<RefCell<AppState>>,
    worker: &Arc<WorkerPool>,
    req_counter: &Arc<AtomicU64>,
    delay_ms: u64,
) {
    let st_t = state.clone();
    let w_t = worker.clone();
    let rc_t = req_counter.clone();
    let ui_t = ui_weak.clone();
    state.borrow_mut().settle_render_timer.start(TimerMode::SingleShot, Duration::from_millis(delay_ms), move || {
        let Some(u) = ui_t.upgrade() else { return };
        let mut s = st_t.borrow_mut();
        s.zoom_settling = false;
        dispatch_visible_renders(&u, &mut s, &w_t, &rc_t);
    });
}

#[cfg(target_os = "windows")]
fn set_scroll_instant_nosync(ui: &MainWindow, state: &mut AppState, nx: f32, ny: f32) {
    let cx = nx.clamp(state.scroll_min_x, 0.0);
    let cy = ny.clamp(state.scroll_min_y, 0.0);
    state.scroll_active = false;
    state.scroll_timer.stop();
    state.scroll_target_x = cx;
    state.scroll_target_y = cy;
    state.scroll_last_x = cx;
    state.scroll_last_y = cy;
    ui.set_doc_content_x(cx);
    ui.set_doc_content_y(cy);
    sync_current_page_from_scroll(ui, state, cx, cy);
    reveal_thumb(ui, state);
}

fn set_scroll_instant(ui: &MainWindow, state: &mut AppState, nx: f32, ny: f32) {
    let cx = nx.clamp(state.scroll_min_x, 0.0);
    let cy = ny.clamp(state.scroll_min_y, 0.0);
    state.scroll_active = false;
    state.scroll_timer.stop();
    state.scroll_target_x = cx;
    state.scroll_target_y = cy;
    state.scroll_last_x = cx;
    state.scroll_last_y = cy;
    ui.set_doc_content_x(cx);
    ui.set_doc_content_y(cy);
    sync_current_page_from_scroll(ui, state, cx, cy);
    sync_visible_slices(ui, state, false);
    reveal_thumb(ui, state);
}

fn target_scroll_for_page(state: &AppState, page: u32) -> Option<(f32, f32)> {
    let r = state.layout.pages.get(page as usize)?;
    let vw = state.last_viewport_w.max(100.0);
    let vh = state.last_viewport_h.max(100.0);
    let pad = if state.view_mode == 1 { 8.0 } else { 12.0 };
    if state.view_mode == 1 {
        let tx = if r.w < vw { -((r.x + r.w * 0.5) - vw * 0.5) } else { -(r.x - pad) };
        let ty = if r.h < vh { -((r.y + r.h * 0.5) - vh * 0.5) } else { -(r.y - pad) };
        Some((tx.clamp(state.scroll_min_x, 0.0), ty.clamp(state.scroll_min_y, 0.0)))
    } else {
        let tx = if r.w < vw { -((r.x + r.w * 0.5) - vw * 0.5) } else { -(r.x - pad) };
        let ty = -(r.y - pad);
        Some((tx.clamp(state.scroll_min_x, 0.0), ty.clamp(state.scroll_min_y, 0.0)))
    }
}

fn apply_zoom_anchored(ui: &MainWindow, state: &mut AppState, new_zoom_f: f32, anchor_sx: f32, anchor_sy: f32) -> bool {
    if state.active_doc.is_none() || state.doc_pages.is_empty() {
        return false;
    }
    if state.active_doc.as_ref().map(|d| d.kind) == Some(DocumentKind::Sheets) {
        return false;
    }
    let old_zoom_f = state.zoom_f;
    let clamped = new_zoom_f.clamp(MIN_ZOOM_PCT as f32, MAX_ZOOM_PCT as f32);
    if (clamped - old_zoom_f).abs() < 0.05 {
        return false;
    }

    let horizontal = state.view_mode == 1;
    let old_vx = ui.get_doc_content_x();
    let old_vy = ui.get_doc_content_y();
    let cx_old = anchor_sx - old_vx;
    let cy_old = anchor_sy - old_vy;

    let anchor_idx = state.layout.nearest_page(cx_old, cy_old, horizontal);
    let anchor_uv = anchor_idx.and_then(|idx| {
        let r = state.layout.pages.get(idx)?;
        Some((idx, (cx_old - r.x) / r.w.max(1.0), (cy_old - r.y) / r.h.max(1.0)))
    });

    state.zoom_f = clamped;
    state.zoom_pct = clamped.round() as i32;
    ui.set_zoom_pct(state.zoom_pct);

    recompute_layout(ui, state);

    if let Some((idx, u, v)) = anchor_uv {
        if let Some(nr) = state.layout.pages.get(idx) {
            let new_cx = nr.x + u * nr.w;
            let new_cy = nr.y + v * nr.h;
            let nx = (anchor_sx - new_cx).clamp(state.scroll_min_x, 0.0);
            let ny = (anchor_sy - new_cy).clamp(state.scroll_min_y, 0.0);
            #[cfg(target_os = "windows")]
            set_scroll_instant_nosync(ui, state, nx, ny);
            #[cfg(not(target_os = "windows"))]
            set_scroll_instant(ui, state, nx, ny);
        }
    }
    sync_visible_slices(ui, state, true);
    true
}

fn record_recent(state: &mut AppState, info: &DocumentInfo, path: &str) {
    let (existing_pin, existing_page) = state.library.recents.iter().find(|r| r.path == path).map(|r| (r.pinned, r.last_page)).unwrap_or((false, 0));
    state.library.recents.retain(|r| r.path != path);
    state.library.recents.insert(
        0,
        RecentFile {
            path: path.to_string(),
            name: info.name.clone(),
            kind: file_kind_badge(&info.name).into(),
            last_opened: chrono::Utc::now().timestamp_millis(),
            size_bytes: info.file_size,
            page_count: info.pages.len() as u32,
            last_page: if state.settings.remember_last_page { existing_page } else { 0 },
            pinned: existing_pin,
        },
    );
    let limit = state.settings.recents_limit.clamp(10, 80) as usize;
    state.library.recents.sort_by_key(|r| (!r.pinned, -r.last_opened));
    state.library.recents.truncate(limit);
    prune_thumbs(state);
    let _ = state.paths.save_library(&state.library);
}

fn copy_to_clipboard(text: &str) -> bool {
    arboard::Clipboard::new().and_then(|mut cb| cb.set_text(text.to_string())).is_ok()
}

fn handle_worker_event(
    ui_weak: &Weak<MainWindow>,
    state: &Rc<RefCell<AppState>>,
    engine: &Arc<EngineBridge>,
    worker: &Arc<WorkerPool>,
    req_counter: &Arc<AtomicU64>,
    backdrop_req_id: &Arc<AtomicU64>,
    ev: WorkerEvent,
) {
    let Some(ui) = ui_weak.upgrade() else {
        return;
    };
    if let WorkerEvent::ModalBackdropReady { image, request_id } = ev {
        // Handle outside AppState borrow so stale/late blur results never re-enter or crash.
        let latest = backdrop_req_id.load(Ordering::Acquire);
        let valid_buf = (image.width as usize)
            .checked_mul(image.height as usize)
            .and_then(|px| px.checked_mul(4))
            .is_some_and(|need| need > 0 && image.rgba.len() >= need);
        if request_id == latest && ui.get_any_modal_open() && !ui.get_clean_appearance() && valid_buf {
            ui.set_modal_backdrop_image(to_slint_image(image));
            ui.set_modal_backdrop_ready(true);
        }
        return;
    }
    if let WorkerEvent::OpenNeedsPassword { path, wrong } = ev {
        let name = std::path::Path::new(&path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| path.clone());
        state.borrow_mut().pending_password_path = Some(path);
        ui.set_password_file_name(name.into());
        ui.set_password_wrong(wrong);
        ui.set_password_input("".into());
        ui.set_password_modal_open(true);
        return;
    }
    if let WorkerEvent::ToolFinished { kind: _, message, result_path, is_dir } = ev {
        ui.set_tool_running(false);
        ui.set_tool_progress_text("".into());
        ui.set_tool_progress_frac(0.0);
        ui.set_tool_open_password("".into());
        ui.set_tool_confirm_password("".into());
        ui.set_tool_owner_password("".into());
        ui.set_tool_show_password(false);
        ui.set_tool_needs_owner_pw(false);
        ui.set_tool_inline_error("".into());
        ui.set_tool_modal_open(false);
        let mut st = state.borrow_mut();
        show_toast_with_result(&ui, &mut st, message, result_path, is_dir);
        return;
    }
    if let WorkerEvent::SystemDarkDetected(dark) = ev {
        SYSTEM_DARK_CACHE.store(if dark { 1 } else { 0 }, Ordering::Release);
        let use_system = state.borrow().settings.theme == ThemeChoice::System;
        if use_system {
            ui.set_dark_mode(dark);
            let mut st = state.borrow_mut();
            sheet_sync_viewport(&ui, &mut st, engine, false);
        }
        return;
    }
    let mut st = state.borrow_mut();

    match ev {
        WorkerEvent::DialogPickedFile(path) => {
            let abs = std::fs::canonicalize(&path).unwrap_or(path);
            {
                let p = abs.to_string_lossy().into_owned();
                if let Some(existing_idx) = st.open_docs.iter().position(|t| t.path == p) {
                    save_active_doc_snapshot(&ui, &mut st);
                    activate_doc_tab(&ui, &mut st, existing_idx, worker, req_counter);
                } else {
                    worker.send(WorkerJob::OpenFile { path: p, password: None });
                }
            }
        }
        WorkerEvent::DialogPickedFolder(path) => {
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| path.display().to_string());
            let p = path.to_string_lossy().into_owned();
            if !st.library.workspaces.iter().any(|w| w.path == p) {
                st.library.workspaces.push(PinnedWorkspace::new(name.clone(), p));
                let _ = st.paths.save_library(&st.library);
                sync_workspaces(&ui, &st);
                show_toast(&ui, &mut st, format!("Pinned workspace: {name}"), false);
            }
        }
        WorkerEvent::OpenNeedsPassword { .. }
        | WorkerEvent::ToolFinished { .. }
        | WorkerEvent::SystemDarkDetected(_)
        | WorkerEvent::ModalBackdropReady { .. } => unreachable!(),
        WorkerEvent::OpenFailed { path: _, error } => {
            show_toast(&ui, &mut st, format!("Could not open file: {error}"), true);
        }
        WorkerEvent::FileOpened { info, outline, comments, sheets, export_formats: _ } => {
            // PDF page pixel inversion is driven independently by worker.invert_pdf_pages
            // (synced with settings.reading_night_mode), without altering reader_dark_canvas.
            let path = info.path.clone().unwrap_or_default();
            if !path.is_empty() {
                record_recent(&mut st, &info, &path);
                st.failed_thumbs.remove(&path);
                start_skeleton_pulse(&ui, &mut st);
                worker.send(WorkerJob::RenderThumbnail { path: path.clone(), max_side: 320 });
            }
            // Snapshot currently active document before switching to the new tab
            save_active_doc_snapshot(&ui, &mut st);
            sync_dashboard(&ui, &st);

            let default_zoom = st.settings.default_zoom_pct.clamp(MIN_ZOOM_PCT, MAX_ZOOM_PCT);
            let default_vm = if st.settings.reader_horizontal { 1 } else { 0 };
            let mut open_info = info.clone();
            let deck_session = if info.kind == DocumentKind::Slides && path.to_ascii_lowercase().ends_with(".pptx") {
                match deck_session::DeckSession::open(&path, None) {
                    Ok(ds) => {
                        worker.set_deck_pres(info.id, Some(ds.pres()));
                        open_info.read_only_reason = None;
                        open_info.allows_annotation = true;
                        open_info.allows_assembly = true;
                        Some(ds)
                    }
                    Err(_) => None,
                }
            } else {
                None
            };
            let restored_page = if st.settings.remember_last_page {
                st.library
                    .recents
                    .iter()
                    .find(|r| r.path == path)
                    .map(|r| r.last_page)
                    .unwrap_or(0)
                    .min(open_info.pages.len().saturating_sub(1) as u32)
            } else {
                0
            };
            let new_idx = if let Some(pos) = st.open_docs.iter().position(|t| !path.is_empty() && t.path == path) {
                let id = st.open_docs[pos].info.id;
                st.open_docs[pos].closing = false;
                st.closing_timers.remove(&id);
                pos
            } else {
                st.open_docs.push(OpenDocTab {
                    info: open_info.clone(),
                    path,
                    pages: open_info.pages.clone(),
                    outline,
                    comments,
                    sheets,
                    active_sheet: 0,
                    selected_row: 0,
                    selected_col: 0,
                    sheet_view: SheetViewState::default(),
                    current_page: restored_page,
                    zoom_pct: default_zoom,
                    zoom_f: default_zoom as f32,
                    scroll_x: 0.0,
                    scroll_y: 0.0,
                    view_mode: default_vm,
                    search_query: String::new(),
                    search_hits: Vec::new(),
                    active_hit_idx: -1,
                    last_page_text: String::new(),
                    last_slide_notes: String::new(),
                    word_page_rotations: HashMap::new(),
                    deck_session,
                    dirty: false,
                    closing: false,
                });
                st.open_docs.len() - 1
            };
            activate_doc_tab(&ui, &mut st, new_idx, worker, req_counter);
            sync_form_fields(&ui, &mut st, engine);
        }
        WorkerEvent::PageRendered { doc_id, page, zoom_bucket: rendered_bucket, request_id: _, epoch: rendered_epoch, image, page_text, slide_notes } => {
            st.page_cache.finish_in_flight(doc_id, page, rendered_bucket);
            let is_thumb_or_present =
                (rendered_bucket == 50 && (ui.get_slide_strip_open() || ui.get_page_manager_open()))
                || (rendered_bucket == 200 && ui.get_presenting());
            let target_bucket = zoom_bucket(st.zoom_pct);
            let stale_epoch = rendered_epoch < worker.current_render_epoch();
            let stale_bucket = st.active_doc.as_ref().map(|d| d.id) == Some(doc_id)
                && !is_thumb_or_present
                && rendered_bucket != target_bucket;
            if (stale_epoch && !is_thumb_or_present) || stale_bucket {
                return;
            }
            let byte_size = image.rgba.len();
            let slint_img = to_slint_image(image);
            let (visible, _) = if st.active_doc.as_ref().map(|d| d.id) == Some(doc_id) {
                active_pages_window(&st, ui.get_doc_content_x(), ui.get_doc_content_y())
            } else {
                (Vec::new(), Vec::new())
            };
            st.page_cache.insert(doc_id, page, rendered_bucket, slint_img, byte_size, page_text.clone(), slide_notes.clone(), &visible);
            if st.active_doc.as_ref().map(|d| d.id) != Some(doc_id) {
                return;
            }
            // Swap out temporary highlight/markup preview now that the fresh raster arrived
            st.pending_markups.retain(|(d, p, _, _)| !(*d == doc_id && *p == page));
            sync_visible_slices(&ui, &mut st, true);
            if ui.get_presenting() && page == st.current_page {
                if let Some(img) = st.page_cache.best_image(doc_id, page, rendered_bucket) {
                    ui.set_present_image(img);
                    ui.set_present_has_image(true);
                }
            }
            if ui.get_slide_strip_open() && ui.get_doc_kind_id() == 2 {
                sync_slide_thumbs(&ui, &mut st);
            }
            if ui.get_page_manager_open() {
                sync_page_manager(&ui, &mut st);
            }
            if (st.thumb_dragging || ui.get_thumb_preview_visible()) && page == ui.get_thumb_preview_page().max(0) as u32 {
                sync_thumb_preview(&ui, &mut st, page);
            }
            let still_missing = visible.iter().any(|&p| !st.page_cache.has_exact(doc_id, p, target_bucket));
            ui.set_rendering(still_missing);
            if page == st.current_page {
                if !page_text.is_empty() {
                    ui.set_page_text(page_text.clone().into());
                    st.last_page_text = page_text;
                }
                ui.set_slide_notes(slide_notes.into());
            }
        }
        WorkerEvent::PageRenderFailed { doc_id, page, zoom_bucket: rendered_bucket, error } => {
            st.page_cache.finish_in_flight(doc_id, page, rendered_bucket);
            ui.set_rendering(false);
            show_toast(&ui, &mut st, format!("Render failed: {error}"), true);
        }
        WorkerEvent::ThumbnailReady { path, image } => {
            let img = to_slint_image(image);
            st.failed_thumbs.remove(&path);
            st.thumbs.insert(path.clone(), img.clone());
            prune_thumbs(&mut st);
            update_recent_thumb_row(&ui, &path, Some(img), false);
        }
        WorkerEvent::ThumbnailFailed { path } => {
            st.failed_thumbs.insert(path.clone());
            update_recent_thumb_row(&ui, &path, None, true);
        }
        WorkerEvent::SheetLoaded { doc_id, sheet, info, col_widths_pt, cells } => {
            if st.active_doc.as_ref().map(|d| d.id) != Some(doc_id) {
                return;
            }
            let total_rows = info.rows.max(100);
            let total_cols = info.cols.clamp(26, 512);
            st.sheet_view.apply_axes_pt(&col_widths_pt, total_rows, total_cols);
            st.sheet_view.visible_cells.clear();
            for cv in cells {
                st.sheet_view.visible_cells.insert((cv.row, cv.col), cv);
            }
            st.sheet_view.last_window = None;
            ui.set_active_sheet(sheet as i32);
            ui.set_active_sheet_name(info.name.into());
            ui.set_sheet_row_count(info.rows as i32);
            ui.set_sheet_col_count(info.cols as i32);
            sheet_sync_viewport(&ui, &mut st, engine, true);
            sheet_sync_formula_and_format(&ui, &mut st, engine, true);
            sheet_update_selection_stats(&ui, &mut st, engine);
        }
        WorkerEvent::SheetSearchFinished { doc_id, sheet, query, hits } => {
            if let Some(tab) = st.open_docs.iter_mut().find(|t| t.info.id == doc_id) {
                if tab.active_sheet == sheet {
                    tab.sheet_view.find_query = query.clone();
                    tab.sheet_view.find_hit_set = hits.iter().map(|h| (h.row0, h.col0)).collect();
                    tab.sheet_view.find_hits = hits.clone();
                    tab.sheet_view.find_active_idx = if hits.is_empty() { -1 } else { 0 };
                }
            }
            if st.active_doc.as_ref().map(|d| d.id) != Some(doc_id) || st.active_sheet != sheet {
                return;
            }
            st.sheet_view.find_query = query;
            st.sheet_view.find_hit_set = hits.iter().map(|h| (h.row0, h.col0)).collect();
            let first = hits.first().copied();
            st.sheet_view.find_hits = hits;
            st.sheet_view.find_active_idx = if first.is_some() { 0 } else { -1 };
            if let Some(h) = first {
                st.sheet_view.sel_row = h.row0;
                st.sheet_view.sel_col = h.col0;
                st.sheet_view.sel_anchor_row = h.row0;
                st.sheet_view.sel_anchor_col = h.col0;
                st.sheet_view.sel_end_row = h.row0;
                st.sheet_view.sel_end_col = h.col0;
                st.sheet_view.ensure_cell_visible(h.row0, h.col0, true);
                sheet_sync_viewport(&ui, &mut st, engine, true);
                sheet_sync_formula_and_format(&ui, &mut st, engine, true);
                sheet_update_selection_stats(&ui, &mut st, engine);
            } else {
                sheet_sync_viewport(&ui, &mut st, engine, false);
            }
        }
        WorkerEvent::SearchFinished { doc_id, query, hits } => {
            if let Some(tab) = st.open_docs.iter_mut().find(|t| t.info.id == doc_id) {
                tab.search_query = query;
                tab.search_hits = hits.clone();
                tab.active_hit_idx = if hits.is_empty() { -1 } else { 0 };
            }
            if st.active_doc.as_ref().map(|d| d.id) != Some(doc_id) {
                return;
            }
            let active_idx = if hits.is_empty() { -1 } else { 0 };
            st.search_hits = hits.clone();
            st.active_hit_idx = active_idx;
            ui.set_search_hits(ModelRc::new(VecModel::from(search_hit_rows(&hits))));
            ui.set_active_hit_idx(active_idx);
            sync_visible_slices(&ui, &mut st, true);
            if let Some(first) = hits.first() {
                if let Some((tx, ty)) = target_scroll_for_page(&st, first.range.page) {
                    set_scroll_instant(&ui, &mut st, tx, ty);
                    dispatch_visible_renders(&ui, &mut st, worker, req_counter);
                }
            }
        }
        WorkerEvent::DocRefreshed { info, outline, comments } => {
            let is_active = st.active_doc.as_ref().map(|d| d.id) == Some(info.id);
            if is_active {
                let new_len = info.pages.len() as u32;
                if info.kind == DocumentKind::Word {
                    st.word_page_rotations.retain(|&k, _| k < new_len);
                } else {
                    st.word_page_rotations.clear();
                }
            }
            let effective_pages = if is_active && info.kind == DocumentKind::Word {
                apply_word_rotations(&info.pages, &st.word_page_rotations)
            } else if info.kind == DocumentKind::Word {
                if let Some(tab) = st.open_docs.iter().find(|t| t.info.id == info.id) {
                    apply_word_rotations(&info.pages, &tab.word_page_rotations)
                } else {
                    info.pages.clone()
                }
            } else {
                info.pages.clone()
            };
            let active_rots = if is_active { Some(st.word_page_rotations.clone()) } else { None };
            if let Some(tab) = st.open_docs.iter_mut().find(|t| t.info.id == info.id) {
                tab.info = info.clone();
                if let Some(rots) = active_rots {
                    tab.word_page_rotations = rots;
                } else if info.kind == DocumentKind::Word {
                    let new_len = info.pages.len() as u32;
                    tab.word_page_rotations.retain(|&k, _| k < new_len);
                }
                tab.pages = effective_pages.clone();
                tab.outline = outline.clone();
                tab.comments = comments.clone();
            }
            if is_active {
                // Keep existing cached bitmaps displayed continuously when page count is unchanged
                // (e.g. highlight/underline/strikeout) to completely eliminate document flashing.
                if st.doc_pages.len() == effective_pages.len() {
                    st.page_cache.invalidate_keep_stale(info.id, None);
                } else {
                    st.page_cache.clear_doc(info.id);
                    st.pending_markups.retain(|(d, _, _, _)| *d != info.id);
                }
                st.doc_pages = effective_pages;
                st.doc_outline = outline.clone();
                st.doc_comments = comments.clone();
                if !st.doc_pages.is_empty() && st.current_page >= st.doc_pages.len() as u32 {
                    st.current_page = st.doc_pages.len() as u32 - 1;
                }
                sync_doc_meta(&ui, &info);
                ui.set_doc_page_size(format_page_size(st.doc_pages.get(st.current_page as usize)).into());
                sync_outline_and_comments(&ui, &outline, &comments);
                st.active_doc = Some(info);
                sync_form_fields(&ui, &mut st, engine);
                sync_added_text_items(&ui, &mut st, engine);
                sync_open_docs(&ui, &st);
                recompute_layout(&ui, &mut st);
                sync_visible_slices(&ui, &mut st, true);
                if ui.get_page_manager_open() {
                    sync_page_manager(&ui, &mut st);
                }
                dispatch_visible_renders(&ui, &mut st, worker, req_counter);
            }
        }
        WorkerEvent::Saved { doc_id, path, message } => {
            show_toast(&ui, &mut st, message, false);
            if let Ok(mut info) = engine.document(doc_id) {
                if let Some(tab) = st.open_docs.iter_mut().find(|t| t.info.id == doc_id) {
                    if let Some(ds) = tab.deck_session.as_mut() {
                        ds.dirty = false;
                        ds.path = path.clone();
                        info.pages = ds.page_infos();
                        info.dirty = false;
                        info.undo = ds.undo_label();
                        info.redo = ds.redo_label();
                        info.read_only_reason = None;
                        info.allows_annotation = true;
                        info.allows_assembly = true;
                    }
                    tab.info = info.clone();
                    tab.path = path.clone();
                }
                if st.active_doc.as_ref().map(|d| d.id) == Some(doc_id) {
                    if let Some(ds) = st.deck_session.as_mut() {
                        ds.dirty = false;
                        ds.path = path.clone();
                    }
                    sync_doc_meta(&ui, &info);
                    st.active_doc = Some(info);
                    st.active_doc_path = Some(path);
                }
                sync_open_docs(&ui, &st);
            }
        }
        WorkerEvent::Exported { message, .. } => {
            show_toast(&ui, &mut st, message, false);
        }
        WorkerEvent::MergeCompleted { out_path } => {
            show_toast(&ui, &mut st, "Merged PDF saved — opening...", false);
            worker.send(WorkerJob::OpenFile { path: out_path, password: None });
        }
        WorkerEvent::WordMerged { doc_id } => {
            show_toast(&ui, &mut st, "Document merged", false);
            if st.active_doc.as_ref().map(|d| d.id) == Some(doc_id) {
                st.page_cache.clear_doc(doc_id);
                let bucket = zoom_bucket(st.zoom_pct);
                let (pw, ph) = st.doc_pages.get(st.current_page as usize).map(|p| (p.width, p.height)).unwrap_or((612.0, 792.0));
                let scale = raster_scale_for_page(bucket, pw, ph);
                let req_id = req_counter.fetch_add(1, Ordering::Relaxed) + 1;
                let rotation_deg = doc_page_rotation(&st, st.current_page);
                worker.send(WorkerJob::RefreshDocState {
                    doc_id,
                    page: st.current_page,
                    scale,
                    zoom_bucket: bucket,
                    request_id: req_id,
                    rotation_deg,
                });
            }
        }
        WorkerEvent::SplitCompleted { out_dir } => {
            show_toast(&ui, &mut st, format!("Split PDF saved to {out_dir}"), false);
        }
        WorkerEvent::ExtractCompleted { out_path } => {
            show_toast(&ui, &mut st, "Extracted pages — opening...", false);
            worker.send(WorkerJob::OpenFile { path: out_path, password: None });
        }
        WorkerEvent::SignatureAdded => {
            show_toast(&ui, &mut st, "Signature placed", false);
            if let Some(d) = st.active_doc.as_ref() {
                let bucket = zoom_bucket(st.zoom_pct);
                let (pw, ph) = st.doc_pages.get(st.current_page as usize).map(|p| (p.width, p.height)).unwrap_or((612.0, 792.0));
                let scale = raster_scale_for_page(bucket, pw, ph);
                let req_id = req_counter.fetch_add(1, Ordering::Relaxed) + 1;
                worker.send(WorkerJob::RefreshDocState {
                    doc_id: d.id,
                    page: st.current_page,
                    scale,
                    zoom_bucket: bucket,
                    request_id: req_id,
                    rotation_deg: 0,
                });
            }
        }
        WorkerEvent::SettingsExportPicked(path) => {
            match serde_json::to_vec_pretty(&st.settings)
                .map_err(|e| format!("serialize: {e}"))
                .and_then(|bytes| std::fs::write(&path, bytes).map_err(|e| format!("write {}: {e}", path.display())))
            {
                Ok(()) => show_toast(&ui, &mut st, format!("Exported settings to {}", path.display()), false),
                Err(e) => show_toast(&ui, &mut st, format!("Export failed: {e}"), true),
            }
        }
        WorkerEvent::SettingsImportPicked(path) => {
            let parsed = std::fs::read(&path)
                .map_err(|e| format!("read {}: {e}", path.display()))
                .and_then(|bytes| serde_json::from_slice::<AppSettings>(&bytes).map_err(|e| format!("invalid settings JSON: {e}")));
            match parsed {
                Ok(imported) => {
                    st.settings = imported;
                    let limit = st.settings.recents_limit.clamp(10, 80) as usize;
                    st.library.recents.truncate(limit);
                    prune_thumbs(&mut st);
                    let _ = st.paths.save_settings(&st.settings);
                    let _ = st.paths.save_library(&st.library);
                    apply_settings_to_ui(&ui, &st.settings);
                    sync_dashboard(&ui, &st);
                    show_toast(&ui, &mut st, "Settings imported", false);
                }
                Err(e) => show_toast(&ui, &mut st, format!("Import failed: {e}"), true),
            }
        }
        WorkerEvent::ToolFilesPicked { kind: _, append, paths } => {
            if append {
                for p in paths {
                    if !st.tool_files.contains(&p) {
                        st.tool_files.push(p);
                    }
                }
            } else {
                st.tool_files = paths;
            }
            sync_tool_files(&ui, &st);
        }
        WorkerEvent::ToolProgress { kind: _, message, fraction } => {
            ui.set_tool_running(true);
            ui.set_tool_progress_text(message.into());
            ui.set_tool_progress_frac(fraction);
        }
        WorkerEvent::ToolFailed { kind: _, error } => {
            ui.set_tool_running(false);
            ui.set_tool_progress_text("".into());
            ui.set_tool_progress_frac(0.0);
            if !error.is_empty() {
                show_toast(&ui, &mut st, format!("Tool failed: {error}"), true);
            }
        }
        WorkerEvent::ToolUnlockError { needs_owner_password, message } => {
            ui.set_tool_running(false);
            ui.set_tool_progress_text("".into());
            ui.set_tool_progress_frac(0.0);
            if needs_owner_password {
                ui.set_tool_needs_owner_pw(true);
            }
            ui.set_tool_inline_error(message.into());
        }
        WorkerEvent::ToolCancelled => {
            ui.set_tool_running(false);
            ui.set_tool_progress_text("".into());
            ui.set_tool_progress_frac(0.0);
        }
        WorkerEvent::Error { message } => {
            show_toast(&ui, &mut st, message, true);
        }
        WorkerEvent::Toast { message, error } => {
            show_toast(&ui, &mut st, message, error);
        }
    }
}

fn main() -> Result<(), slint::PlatformError> {
    artefact::init_logging();

    let paths = AppPaths::resolve();
    install_crash_hook(&paths.data_dir);
    let settings = paths.load_settings();
    let library = paths.load_library();
    let engine = Arc::new(EngineBridge::new());
    let req_counter = Arc::new(AtomicU64::new(0));
    let backdrop_req_id = Arc::new(AtomicU64::new(0));

    let ui = MainWindow::new()?;
    let ui_weak = ui.as_weak();

    // Initialize UI properties from persisted XDG settings
    apply_settings_to_ui(&ui, &settings);
    let initial_view_mode = if settings.reader_horizontal { 1 } else { 0 };
    ui.set_view_mode(initial_view_mode);
    ui.set_app_name(models::APP_NAME.into());
    ui.set_app_version(env!("CARGO_PKG_VERSION").into());
    #[cfg(target_os = "linux")]
    ui.set_platform_label("Linux x86_64 · Slint + XDG Desktop Portals (ashpd)".into());
    #[cfg(target_os = "windows")]
    ui.set_platform_label("Windows x86_64 · Slint + Native Win32".into());
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    ui.set_platform_label(format!("{} · Slint", std::env::consts::OS).into());
    ui.set_engine_version(engine.version().into());
    ui.set_tool_count(engine.tools().len() as i32);
    ui.set_config_path(paths.config_dir.display().to_string().into());
    ui.set_data_path(paths.data_dir.display().to_string().into());
    ui.set_attribution_text(include_str!("../../../ATTRIBUTION.md").into());

    let grid_cols_model = Rc::new(VecModel::<GridColHeader>::default());
    let grid_rows_model = Rc::new(VecModel::<GridRowHeader>::default());
    let grid_cells_model = Rc::new(VecModel::<GridCellData>::default());
    ui.set_grid_cols(ModelRc::from(grid_cols_model.clone()));
    ui.set_grid_rows(ModelRc::from(grid_rows_model.clone()));
    ui.set_grid_cells(ModelRc::from(grid_cells_model.clone()));

    let state = Rc::new(RefCell::new(AppState {
        paths,
        settings,
        library,
        thumbs: HashMap::new(),
        failed_thumbs: HashSet::new(),
        skeleton_timer: Timer::default(),
        open_docs: Vec::new(),
        active_doc_idx: None,
        pending_close_doc_idx: None,
        closing_timers: HashMap::new(),
        tool_files: Vec::new(),
        toast_result_path: None,
        active_doc: None,
        active_doc_path: None,
        pending_password_path: None,
        doc_pages: Vec::new(),
        word_page_rotations: HashMap::new(),
        deck_session: None,
        doc_outline: Vec::new(),
        doc_comments: Vec::new(),
        search_query: String::new(),
        search_hits: Vec::new(),
        active_hit_idx: -1,
        page_manager_selected: HashSet::new(),
        sel_page: None,
        sel_anchor_glyph: None,
        sel_end_glyph: None,
        sel_rects: Vec::new(),
        sel_text: String::new(),
        sel_word_anchor: None,
        sel_word_focus: None,
        pending_markups: Vec::new(),
        ink_page: None,
        ink_stroke: Vec::new(),
        pdf_text_pos: None,
        added_texts: Vec::new(),
        sig_strokes: Vec::new(),
        form_widgets: Vec::new(),
        layout: DocLayout::default(),
        page_cache: PageCache::default(),
        view_mode: initial_view_mode,
        last_visible_key: None,
        current_page: 0,
        zoom_pct: 100,
        zoom_f: 100.0,
        zoom_settling: false,
        settle_render_timer: Timer::default(),
        pill_hide_timer: Timer::default(),
        thumb_hide_timer: Timer::default(),
        thumb_preview_timer: Timer::default(),
        thumb_dragging: false,
        thumb_hovered: false,
        present_hide_timer: Timer::default(),
        present_pill_hovered: false,
        present_prev_fullscreen: false,
        hud_hovered: false,
        dragging: false,
        scroll_target_x: 0.0,
        scroll_target_y: 0.0,
        scroll_last_x: 0.0,
        scroll_last_y: 0.0,
        scroll_min_x: 0.0,
        scroll_min_y: 0.0,
        last_viewport_w: 900.0,
        last_viewport_h: 700.0,
        last_cursor_canvas_x: 450.0,
        last_cursor_canvas_y: 350.0,
        pinch_active: false,
        pinch_start_zoom: 100.0,
        #[cfg(target_os = "windows")]
        canvas_origin_x: 0.0,
        #[cfg(target_os = "windows")]
        canvas_origin_y: 0.0,
        #[cfg(target_os = "windows")]
        zoom_target_f: 100.0,
        #[cfg(target_os = "windows")]
        zoom_anchor_x: 450.0,
        #[cfg(target_os = "windows")]
        zoom_anchor_y: 350.0,
        #[cfg(target_os = "windows")]
        zoom_anim_active: false,
        #[cfg(target_os = "windows")]
        zoom_anim_timer: Timer::default(),
        scroll_active: false,
        scroll_timer: Timer::default(),
        active_sheet: 0,
        sheets: Vec::new(),
        selected_row: 0,
        selected_col: 0,
        sheet_view: SheetViewState::default(),
        grid_cols_model,
        grid_rows_model,
        grid_cells_model,
        active_note_id: None,
        notes_view_mode: 0,
        notes_active_list_id: String::new(),
        notes_active_tag: String::new(),
        inspector_kind: 0,
        active_task_id: None,
        desk_filter: 0,
        desk_search: String::new(),
        last_page_text: String::new(),
        toast_timer: Timer::default(),
    }));

    // Initialize Notes & Lists cleanly with no popup modal open on launch
    {
        let mut st = state.borrow_mut();
        st.notes_active_list_id = st.library.task_lists.first().map(|l| l.id.clone()).unwrap_or_default();
        st.inspector_kind = 0;
        st.active_task_id = None;
        st.zoom_pct = st.settings.default_zoom_pct.clamp(MIN_ZOOM_PCT, MAX_ZOOM_PCT);
        st.zoom_f = st.zoom_pct as f32;
        sync_workspaces(&ui, &st);
        sync_dashboard(&ui, &st);
        sync_notes_workspace(&ui, &st);
        sync_inspector(&ui, &st);
    }

    // Worker pool communicating back to Slint UI thread via invoke_from_event_loop + thread_local! UI_CTX
    let worker = Arc::new(WorkerPool::spawn(engine.clone(), move |ev| {
        let _ = slint::invoke_from_event_loop(move || {
            UI_CTX.with(|slot| {
                if let Some(ctx) = slot.borrow().as_ref() {
                    handle_worker_event(&ctx.ui_weak, &ctx.state, &ctx.engine, &ctx.worker, &ctx.req_counter, &ctx.backdrop_req_id, ev);
                }
            });
        });
    }));
    UI_CTX.with(|slot| {
        *slot.borrow_mut() = Some(UiContext {
            ui_weak: ui_weak.clone(),
            state: state.clone(),
            engine: engine.clone(),
            worker: worker.clone(),
            req_counter: req_counter.clone(),
            backdrop_req_id: backdrop_req_id.clone(),
        });
    });

    // Probe desktop colour scheme asynchronously so UI startup never blocks on D-Bus/gsettings.
    worker.set_invert_pdf_pages(state.borrow().settings.reading_night_mode);
    worker.send(WorkerJob::DetectSystemDark);

    // Queue thumbnails for existing recent files
    {
        let mut st = state.borrow_mut();
        let paths: Vec<String> = st.library.recents.iter().take(12).map(|r| r.path.clone()).collect();
        let mut any_queued = false;
        for p in paths {
            if std::path::Path::new(&p).is_file() {
                worker.send(WorkerJob::RenderThumbnail { path: p, max_side: 320 });
                any_queued = true;
            } else {
                st.failed_thumbs.insert(p);
            }
        }
        // Recents beyond the initial batch are not queued at startup; mark them static.
        let extra: Vec<String> = st.library.recents.iter().skip(12).map(|r| r.path.clone()).collect();
        for p in extra {
            st.failed_thumbs.insert(p);
        }
        if any_queued {
            start_skeleton_pulse(&ui, &mut st);
        }
        sync_dashboard(&ui, &st);
    }

    // CLI file argument: `paperfall path/to/file.pdf`
    if let Some(arg) = std::env::args().nth(1) {
        let p = PathBuf::from(&arg);
        if p.is_file() {
            if let Ok(abs) = std::fs::canonicalize(&p) {
                worker.send(WorkerJob::OpenFile { path: abs.to_string_lossy().into_owned(), password: None });
            }
        }
    }

    // ---- Shell & Dialog Callbacks ----
    {
        let w = worker.clone();
        ui.on_open_file_dialog(move || w.send(WorkerJob::PickOpenDocument { current_folder: None }));
    }
    {
        let w = worker.clone();
        ui.on_open_workspace_folder(move |folder| {
            let path = PathBuf::from(folder.as_str());
            let current_folder = if path.is_dir() { Some(path) } else { None };
            w.send(WorkerJob::PickOpenDocument { current_folder });
        });
    }
    {
        let st = state.clone();
        let w = worker.clone();
        let rc = req_counter.clone();
        let ui_w = ui_weak.clone();
        ui.on_open_file_path(move |p| {
            let target = p.to_string();
            let existing = st.borrow().open_docs.iter().position(|t| t.path == target);
            if let Some(idx) = existing {
                if let Some(u) = ui_w.upgrade() {
                    let mut s = st.borrow_mut();
                    save_active_doc_snapshot(&u, &mut s);
                    activate_doc_tab(&u, &mut s, idx, &w, &rc);
                }
            } else {
                w.send(WorkerJob::OpenFile { path: target, password: None });
            }
        });
    }
    {
        let st = state.clone();
        let w = worker.clone();
        let rc = req_counter.clone();
        let ui_w = ui_weak.clone();
        ui.on_select_open_doc(move |idx| {
            let Some(u) = ui_w.upgrade() else { return };
            let i = idx.max(0) as usize;
            let focus_only = {
                let mut s = st.borrow_mut();
                if i >= s.open_docs.len() || s.open_docs[i].closing {
                    return;
                }
                if s.active_doc_idx != Some(i) {
                    save_active_doc_snapshot(&u, &mut s);
                    activate_doc_tab(&u, &mut s, i, &w, &rc);
                    false
                } else {
                    true
                }
            };
            if focus_only {
                u.set_active_tab(1);
            }
        });
    }
    {
        let st = state.clone();
        let eng = engine.clone();
        let w = worker.clone();
        let rc = req_counter.clone();
        let ui_w = ui_weak.clone();
        ui.on_close_open_doc(move |idx| {
            let Some(u) = ui_w.upgrade() else { return };
            let i = idx.max(0) as usize;
            let (prompt_name, close_now) = {
                let mut s = st.borrow_mut();
                let Some(tab) = s.open_docs.get(i) else {
                    return;
                };
                if tab.closing {
                    return;
                }
                let is_dirty = if s.active_doc_idx == Some(i) { u.get_doc_dirty() } else { tab.dirty };
                if s.settings.confirm_unsaved_close && is_dirty {
                    let name = tab.info.name.clone();
                    s.pending_close_doc_idx = Some(i);
                    (Some(name), false)
                } else {
                    (None, true)
                }
            };
            if close_now {
                begin_close_open_doc(&st, &u, &eng, &w, &rc, i);
            } else if let Some(name) = prompt_name {
                u.set_confirm_unsaved_file_name(name.into());
                u.set_confirm_unsaved_modal_open(true);
            }
        });
    }
    {
        let st = state.clone();
        let eng = engine.clone();
        let w = worker.clone();
        let rc = req_counter.clone();
        let ui_w = ui_weak.clone();
        ui.on_confirm_close_unsaved_yes(move || {
            let Some(u) = ui_w.upgrade() else { return };
            u.set_confirm_unsaved_modal_open(false);
            let pending = st.borrow_mut().pending_close_doc_idx.take();
            if let Some(i) = pending {
                begin_close_open_doc(&st, &u, &eng, &w, &rc, i);
            }
        });
    }
    {
        let st = state.clone();
        let ui_w = ui_weak.clone();
        ui.on_confirm_close_unsaved_cancel(move || {
            st.borrow_mut().pending_close_doc_idx = None;
            if let Some(u) = ui_w.upgrade() {
                u.set_confirm_unsaved_modal_open(false);
            }
        });
    }
    {
        let w = worker.clone();
        ui.on_pin_workspace_dialog(move || w.send(WorkerJob::PickFolder));
    }
    {
        let st = state.clone();
        let ui_w = ui_weak.clone();
        ui.on_remove_workspace(move |id| {
            let mut s = st.borrow_mut();
            let removed_name = s.library.workspaces.iter().find(|w| w.id == id.as_str()).map(|w| w.name.clone());
            if let Some(name) = removed_name {
                s.library.workspaces.retain(|w| w.id != id.as_str());
                let _ = s.paths.save_library(&s.library);
                if let Some(u) = ui_w.upgrade() {
                    sync_workspaces(&u, &s);
                    show_toast(&u, &mut s, format!("Removed workspace: {name}"), false);
                }
            }
        });
    }
    {
        let st = state.clone();
        let ui_w = ui_weak.clone();
        ui.on_toggle_sidebar(move || {
            let mut s = st.borrow_mut();
            s.settings.sidebar_collapsed = !s.settings.sidebar_collapsed;
            let _ = s.paths.save_settings(&s.settings);
            if let Some(u) = ui_w.upgrade() {
                u.set_sidebar_collapsed(s.settings.sidebar_collapsed);
            }
        });
    }
    {
        let st = state.clone();
        let w = worker.clone();
        let rc = req_counter.clone();
        let ui_w = ui_weak.clone();
        ui.on_viewer_start_present(move || {
            let Some(u) = ui_w.upgrade() else { return };
            let can_present = {
                let mut s = st.borrow_mut();
                let Some(d) = s.active_doc.as_ref() else { return };
                if d.kind != DocumentKind::Slides || s.doc_pages.is_empty() {
                    false
                } else {
                    s.present_prev_fullscreen = u.get_is_fullscreen();
                    s.present_pill_hovered = false;
                    true
                }
            };
            if !can_present {
                return;
            }
            u.set_viewer_open_menu(0);
            u.set_viewer_search_open(false);
            u.set_viewer_right_open(false);
            u.set_present_blackout(false);
            u.set_present_laser(false);
            u.set_presenting(true);
            u.window().set_fullscreen(true);
            u.set_is_fullscreen(true);
            let mut s = st.borrow_mut();
            sync_present_slide(&u, &mut s, &w, &rc);
            reveal_present_pill(&u, &mut s);
        });
    }
    {
        let st = state.clone();
        let w = worker.clone();
        let rc = req_counter.clone();
        let ui_w = ui_weak.clone();
        ui.on_viewer_exit_present(move || {
            let Some(u) = ui_w.upgrade() else { return };
            let restore_fs = {
                let mut s = st.borrow_mut();
                s.present_hide_timer.stop();
                s.present_pill_hovered = false;
                s.present_prev_fullscreen
            };
            u.set_presenting(false);
            u.set_present_blackout(false);
            u.set_present_laser(false);
            u.window().set_fullscreen(restore_fs);
            u.set_is_fullscreen(restore_fs);
            let mut s = st.borrow_mut();
            recompute_layout(&u, &mut s);
            if let Some((tx, ty)) = target_scroll_for_page(&s, s.current_page) {
                set_scroll_instant(&u, &mut s, tx, ty);
            }
            sync_visible_slices(&u, &mut s, true);
            dispatch_visible_renders(&u, &mut s, &w, &rc);
        });
    }
    {
        let st = state.clone();
        let ui_w = ui_weak.clone();
        ui.on_present_mouse_moved(move || {
            if let Some(u) = ui_w.upgrade() {
                reveal_present_pill(&u, &mut st.borrow_mut());
            }
        });
    }
    {
        let st = state.clone();
        let ui_w = ui_weak.clone();
        ui.on_present_pill_hover(move |hovered| {
            let Some(u) = ui_w.upgrade() else { return };
            let mut s = st.borrow_mut();
            s.present_pill_hovered = hovered;
            if hovered {
                s.present_hide_timer.stop();
                u.set_present_pill_visible(true);
            } else if u.get_presenting() {
                reveal_present_pill(&u, &mut s);
            }
        });
    }
    {
        let st = state.clone();
        let w = worker.clone();
        let rc = req_counter.clone();
        let ui_w = ui_weak.clone();
        ui.on_present_goto_slide(move |slide| {
            let Some(u) = ui_w.upgrade() else { return };
            let mut s = st.borrow_mut();
            if s.doc_pages.is_empty() {
                return;
            }
            s.current_page = slide.clamp(0, s.doc_pages.len() as i32 - 1) as u32;
            sync_present_slide(&u, &mut s, &w, &rc);
        });
    }
    {
        let st = state.clone();
        let w = worker.clone();
        let rc = req_counter.clone();
        let ui_w = ui_weak.clone();
        ui.on_viewer_toggle_slide_strip(move || {
            let Some(u) = ui_w.upgrade() else { return };
            let next = !u.get_slide_strip_open();
            u.set_slide_strip_open(next);
            if next {
                let mut s = st.borrow_mut();
                sync_slide_thumbs(&u, &mut s);
                start_skeleton_pulse(&u, &mut s);
                dispatch_slide_thumbs(&mut s, &w, &rc);
            }
        });
    }
    {
        let st = state.clone();
        let ui_w = ui_weak.clone();
        ui.on_toggle_fullscreen(move || {
            if let Some(u) = ui_w.upgrade() {
                let next = !u.get_is_fullscreen();
                u.window().set_fullscreen(next);
                u.set_is_fullscreen(next);
                let mut s = st.borrow_mut();
                recompute_layout(&u, &mut s);
                sync_visible_slices(&u, &mut s, true);
                reveal_pill(&u, &mut s);
            }
        });
    }
    {
        let st = state.clone();
        let ui_w = ui_weak.clone();
        ui.on_exit_fullscreen(move || {
            if let Some(u) = ui_w.upgrade() {
                u.window().set_fullscreen(false);
                u.set_is_fullscreen(false);
                let mut s = st.borrow_mut();
                recompute_layout(&u, &mut s);
                sync_visible_slices(&u, &mut s, true);
                reveal_pill(&u, &mut s);
            }
        });
    }
    {
        let st = state.clone();
        let eng = engine.clone();
        let ui_w = ui_weak.clone();
        ui.on_toggle_theme(move || {
            let (now_dark, theme_idx) = {
                let mut s = st.borrow_mut();
                let now_dark = !resolve_dark(s.settings.theme);
                s.settings.theme = if now_dark { ThemeChoice::Dark } else { ThemeChoice::Light };
                s.settings.reader_dark_canvas = now_dark;
                let _ = s.paths.save_settings(&s.settings);
                (now_dark, s.settings.theme.as_index())
            };
            if let Some(u) = ui_w.upgrade() {
                u.set_dark_mode(now_dark);
                u.set_reader_dark_canvas(now_dark);
                u.set_theme_choice(theme_idx);
                let mut s = st.borrow_mut();
                sheet_sync_viewport(&u, &mut s, &eng, false);
            }
        });
    }
    {
        let st = state.clone();
        let eng = engine.clone();
        let w = worker.clone();
        let ui_w = ui_weak.clone();
        ui.on_theme_changed(move |idx| {
            let theme = ThemeChoice::from_index(idx);
            let dark = resolve_dark(theme);
            {
                let mut s = st.borrow_mut();
                s.settings.theme = theme;
                s.settings.reader_dark_canvas = dark;
                let _ = s.paths.save_settings(&s.settings);
            }
            if let Some(u) = ui_w.upgrade() {
                u.set_dark_mode(dark);
                u.set_reader_dark_canvas(dark);
                let mut s = st.borrow_mut();
                sheet_sync_viewport(&u, &mut s, &eng, false);
            }
            if theme == ThemeChoice::System {
                w.send(WorkerJob::DetectSystemDark);
            }
        });
    }
    {
        let st = state.clone();
        let ui_w = ui_weak.clone();
        ui.on_clean_toggled(move |v| {
            {
                let mut s = st.borrow_mut();
                s.settings.clean_appearance = v;
                let _ = s.paths.save_settings(&s.settings);
            }
            if let Some(u) = ui_w.upgrade() {
                u.set_clean_appearance(v);
            }
        });
    }
    {
        let st = state.clone();
        let ui_w = ui_weak.clone();
        ui.on_labels_toggled(move |v| {
            {
                let mut s = st.borrow_mut();
                s.settings.toolbar_labels = v;
                let _ = s.paths.save_settings(&s.settings);
            }
            if let Some(u) = ui_w.upgrade() {
                u.set_toolbar_labels(v);
            }
        });
    }
    {
        let st = state.clone();
        let ui_w = ui_weak.clone();
        ui.on_font_toggled(move |v| {
            {
                let mut s = st.borrow_mut();
                s.settings.system_font = v;
                let _ = s.paths.save_settings(&s.settings);
            }
            if let Some(u) = ui_w.upgrade() {
                u.set_system_font(v);
            }
        });
    }
    {
        let st = state.clone();
        let w = worker.clone();
        let rc = req_counter.clone();
        let ui_w = ui_weak.clone();
        ui.on_night_toggled(move |v| {
            if let Some(u) = ui_w.upgrade() {
                apply_invert_pdf_pages(&u, &st, &w, &rc, v);
            } else {
                let mut s = st.borrow_mut();
                s.settings.reading_night_mode = v;
                let _ = s.paths.save_settings(&s.settings);
                w.set_invert_pdf_pages(v);
            }
        });
    }
    {
        let st = state.clone();
        let w = worker.clone();
        let ui_w = ui_weak.clone();
        ui.on_tool_launch(move |kind_id| {
            let Some(u) = ui_w.upgrade() else { return };
            let Some(_kind) = worker::ToolKind::from_id(kind_id) else {
                return;
            };
            let (title, subtitle, _) = tool_meta(kind_id);
            {
                let mut s = st.borrow_mut();
                s.tool_files.clear();
                sync_tool_files(&u, &s);
            }
            u.set_tool_modal_kind(kind_id);
            u.set_tool_modal_title(title.into());
            u.set_tool_modal_subtitle(subtitle.into());
            u.set_tool_split_every(1);
            u.set_tool_image_dpi(0);
            u.set_tool_open_password("".into());
            u.set_tool_confirm_password("".into());
            u.set_tool_owner_password("".into());
            u.set_tool_show_password(false);
            u.set_tool_needs_owner_pw(false);
            u.set_tool_inline_error("".into());
            u.set_tool_page_spec("all".into());
            u.set_tool_rotate_deg(90);
            u.set_tool_rotate_mode(0);
            u.set_tool_running(false);
            u.set_tool_progress_text("".into());
            u.set_tool_progress_frac(0.0);
            u.set_tool_modal_open(true);
            let folder = st.borrow().active_doc_path.as_ref().and_then(|p| std::path::Path::new(p).parent().map(|d| d.to_path_buf()));
            w.send(WorkerJob::ToolPickFiles { kind: _kind, append: false, current_folder: folder });
        });
    }
    {
        let st = state.clone();
        let w = worker.clone();
        let ui_w = ui_weak.clone();
        ui.on_tool_pick_files(move |append| {
            let Some(u) = ui_w.upgrade() else { return };
            let Some(kind) = worker::ToolKind::from_id(u.get_tool_modal_kind()) else {
                return;
            };
            let folder = st.borrow().active_doc_path.as_ref().and_then(|p| std::path::Path::new(p).parent().map(|d| d.to_path_buf()));
            w.send(WorkerJob::ToolPickFiles { kind, append, current_folder: folder });
        });
    }
    {
        let st = state.clone();
        let ui_w = ui_weak.clone();
        ui.on_tool_remove_file(move |idx| {
            let Some(u) = ui_w.upgrade() else { return };
            let mut s = st.borrow_mut();
            let i = idx.max(0) as usize;
            if i < s.tool_files.len() {
                s.tool_files.remove(i);
                sync_tool_files(&u, &s);
            }
        });
    }
    {
        let st = state.clone();
        let ui_w = ui_weak.clone();
        ui.on_tool_move_file(move |idx, delta| {
            let Some(u) = ui_w.upgrade() else { return };
            let mut s = st.borrow_mut();
            let len = s.tool_files.len();
            let i = idx.max(0) as usize;
            if i >= len || len < 2 {
                return;
            }
            let target = if delta < 0 {
                if i == 0 {
                    return;
                }
                i - 1
            } else {
                if i + 1 >= len {
                    return;
                }
                i + 1
            };
            s.tool_files.swap(i, target);
            sync_tool_files(&u, &s);
        });
    }
    {
        let st = state.clone();
        let w = worker.clone();
        let ui_w = ui_weak.clone();
        ui.on_tool_run(move || {
            let Some(u) = ui_w.upgrade() else { return };
            let kind_id = u.get_tool_modal_kind();
            let Some(kind) = worker::ToolKind::from_id(kind_id) else {
                return;
            };
            let paths = st.borrow().tool_files.clone();
            if paths.is_empty() {
                show_toast(&u, &mut st.borrow_mut(), "Choose at least one input file", true);
                return;
            }
            if matches!(kind, worker::ToolKind::MergePdfs) && paths.len() < 2 {
                show_toast(&u, &mut st.borrow_mut(), "Choose at least two PDFs to merge", true);
                return;
            }
            if matches!(kind, worker::ToolKind::ProtectPdf) {
                let pw = u.get_tool_open_password().to_string();
                let confirm = u.get_tool_confirm_password().to_string();
                if pw.trim().is_empty() {
                    u.set_tool_inline_error("Enter a password to lock this PDF.".into());
                    return;
                }
                if pw != confirm {
                    u.set_tool_inline_error("Passwords do not match.".into());
                    return;
                }
                u.set_tool_inline_error("".into());
            } else if matches!(kind, worker::ToolKind::UnlockPdf) {
                u.set_tool_inline_error("".into());
            }
            let (_, _, suggested) = tool_meta(kind_id);
            let folder = paths.first().and_then(|p| std::path::Path::new(p).parent().map(|d| d.to_path_buf()));
            let dpi_val = u.get_tool_image_dpi();
            let opts = worker::ToolRunOptions {
                kind,
                paths,
                split_every: u.get_tool_split_every().max(1) as u32,
                image_dpi: (dpi_val > 0).then_some(f64::from(dpi_val)),
                open_password: u.get_tool_open_password().to_string(),
                owner_password: u.get_tool_owner_password().to_string(),
                page_spec: u.get_tool_page_spec().to_string(),
                rotate_deg: u.get_tool_rotate_deg(),
                rotate_extract_mode: u.get_tool_rotate_mode(),
            };
            u.set_tool_running(true);
            u.set_tool_progress_text("Waiting for destination…".into());
            u.set_tool_progress_frac(0.12);
            w.send(WorkerJob::ToolRunWithSaveDialog { opts, suggested_name: suggested.into(), current_folder: folder });
        });
    }
    {
        let st = state.clone();
        let ui_w = ui_weak.clone();
        ui.on_tool_close(move || {
            st.borrow_mut().tool_files.clear();
            if let Some(u) = ui_w.upgrade() {
                u.set_tool_open_password("".into());
                u.set_tool_confirm_password("".into());
                u.set_tool_owner_password("".into());
                u.set_tool_show_password(false);
                u.set_tool_needs_owner_pw(false);
                u.set_tool_inline_error("".into());
                u.set_tool_running(false);
                u.set_tool_progress_text("".into());
                u.set_tool_progress_frac(0.0);
                u.set_tool_modal_open(false);
            }
        });
    }
    {
        let st = state.clone();
        let w = worker.clone();
        let ui_w = ui_weak.clone();
        ui.on_toast_open_result(move || {
            let Some(u) = ui_w.upgrade() else { return };
            let target = {
                let mut s = st.borrow_mut();
                u.set_toast_visible(false);
                u.set_toast_has_result(false);
                s.toast_result_path.take()
            };
            let Some((path, is_dir)) = target else { return };
            if is_dir {
                w.send(WorkerJob::OpenPathExternal { path, success_message: None });
            } else {
                w.send(WorkerJob::OpenFile { path, password: None });
            }
        });
    }

    {
        let st = state.clone();
        let ui_w = ui_weak.clone();
        ui.on_zoom_default_changed(move |z| {
            let clamped = z.clamp(MIN_ZOOM_PCT, MAX_ZOOM_PCT);
            {
                let mut s = st.borrow_mut();
                s.settings.default_zoom_pct = clamped;
                let _ = s.paths.save_settings(&s.settings);
            }
            if let Some(u) = ui_w.upgrade() {
                u.set_default_zoom_pct(clamped);
            }
        });
    }
    {
        let st = state.clone();
        let ui_w = ui_weak.clone();
        ui.on_glass_intensity_changed(move |g| {
            let clamped = g.clamp(0, 2);
            {
                let mut s = st.borrow_mut();
                s.settings.glass_intensity = clamped;
                let _ = s.paths.save_settings(&s.settings);
            }
            if let Some(u) = ui_w.upgrade() {
                u.set_glass_intensity(clamped);
            }
        });
    }
    {
        let st = state.clone();
        let ui_w = ui_weak.clone();
        ui.on_reduce_motion_toggled(move |v| {
            {
                let mut s = st.borrow_mut();
                s.settings.reduce_motion = v;
                let _ = s.paths.save_settings(&s.settings);
                if v {
                    s.skeleton_timer.stop();
                    s.scroll_active = false;
                    s.scroll_timer.stop();
                    #[cfg(target_os = "windows")]
                    {
                        s.zoom_anim_active = false;
                        s.zoom_anim_timer.stop();
                    }
                }
            }
            if let Some(u) = ui_w.upgrade() {
                u.set_reduce_motion(v);
                if v {
                    u.set_skeleton_pulse(false);
                }
            }
        });
    }
    {
        let st = state.clone();
        let ui_w = ui_weak.clone();
        ui.on_ui_scale_changed(move |sc| {
            let clamped = sc.clamp(90, 125);
            {
                let mut s = st.borrow_mut();
                s.settings.ui_scale_pct = clamped;
                let _ = s.paths.save_settings(&s.settings);
            }
            if let Some(u) = ui_w.upgrade() {
                u.set_ui_scale_pct(clamped);
            }
        });
    }
    {
        let st = state.clone();
        ui.on_remember_last_page_toggled(move |v| {
            let mut s = st.borrow_mut();
            s.settings.remember_last_page = v;
            let _ = s.paths.save_settings(&s.settings);
        });
    }
    {
        let st = state.clone();
        let ui_w = ui_weak.clone();
        ui.on_default_highlight_changed(move |idx| {
            let clamped = idx.clamp(0, 5);
            {
                let mut s = st.borrow_mut();
                s.settings.default_highlight_color_idx = clamped;
                let _ = s.paths.save_settings(&s.settings);
            }
            if let Some(u) = ui_w.upgrade() {
                u.set_highlight_color_idx(clamped);
            }
        });
    }
    {
        let st = state.clone();
        ui.on_confirm_unsaved_toggled(move |v| {
            let mut s = st.borrow_mut();
            s.settings.confirm_unsaved_close = v;
            let _ = s.paths.save_settings(&s.settings);
        });
    }
    {
        let st = state.clone();
        let ui_w = ui_weak.clone();
        ui.on_recents_limit_changed(move |limit| {
            let mut s = st.borrow_mut();
            let clamped = limit.clamp(10, 80);
            s.settings.recents_limit = clamped;
            s.library.recents.truncate(clamped as usize);
            prune_thumbs(&mut s);
            let _ = s.paths.save_settings(&s.settings);
            let _ = s.paths.save_library(&s.library);
            if let Some(u) = ui_w.upgrade() {
                sync_dashboard(&u, &s);
            }
        });
    }
    {
        let st = state.clone();
        let ui_w = ui_weak.clone();
        ui.on_clear_recents(move || {
            let mut s = st.borrow_mut();
            s.library.recents.clear();
            s.thumbs.clear();
            s.failed_thumbs.clear();
            let _ = s.paths.save_library(&s.library);
            if let Some(u) = ui_w.upgrade() {
                sync_dashboard(&u, &s);
                show_toast(&u, &mut s, "Cleared recent files", false);
            }
        });
    }
    {
        let st = state.clone();
        let w = worker.clone();
        ui.on_open_data_folder(move || {
            let dir = st.borrow().paths.data_dir.clone();
            w.send(WorkerJob::OpenPathExternal { path: dir.display().to_string(), success_message: Some(format!("Opened {}", dir.display())) });
        });
    }
    {
        let st = state.clone();
        let w = worker.clone();
        ui.on_export_settings_backup(move || {
            let folder = Some(st.borrow().paths.config_dir.clone());
            w.send(WorkerJob::PickExportSettings { current_folder: folder });
        });
    }
    {
        let st = state.clone();
        let w = worker.clone();
        ui.on_import_settings_backup(move || {
            let folder = Some(st.borrow().paths.config_dir.clone());
            w.send(WorkerJob::PickImportSettings { current_folder: folder });
        });
    }
    {
        let st = state.clone();
        let eng = engine.clone();
        let ui_w = ui_weak.clone();
        ui.on_copy_diagnostics(move || {
            let mut s = st.borrow_mut();
            let diag = format!(
                "App: {} {}\nEngine: {}\nPlatform: {} ({})\nTheme: {:?} | Clean: {} | Glass: {} | Reduce motion: {} | UI scale: {}%\nConfig: {}\nData: {}\nCrash log: {}",
                models::APP_NAME,
                env!("CARGO_PKG_VERSION"),
                eng.version(),
                std::env::consts::OS,
                std::env::consts::ARCH,
                s.settings.theme,
                s.settings.clean_appearance,
                s.settings.glass_intensity,
                s.settings.reduce_motion,
                s.settings.ui_scale_pct,
                s.paths.config_dir.display(),
                s.paths.data_dir.display(),
                s.paths.data_dir.join("crash.log").display(),
            );
            let ok = copy_to_clipboard(&diag);
            if let Some(u) = ui_w.upgrade() {
                if ok {
                    show_toast(&u, &mut s, "Diagnostics copied to clipboard", false);
                } else {
                    show_toast(&u, &mut s, "Clipboard unavailable", true);
                }
            }
        });
    }

    // ---- Password Modal ----
    {
        let st = state.clone();
        let w = worker.clone();
        let ui_w = ui_weak.clone();
        ui.on_submit_password(move |pw| {
            let path = st.borrow_mut().pending_password_path.take();
            if let Some(path) = path {
                if let Some(u) = ui_w.upgrade() {
                    u.set_password_modal_open(false);
                }
                w.send(WorkerJob::OpenFile { path, password: Some(pw.to_string()) });
            }
        });
    }
    {
        let st = state.clone();
        let ui_w = ui_weak.clone();
        ui.on_cancel_password(move || {
            st.borrow_mut().pending_password_path = None;
            if let Some(u) = ui_w.upgrade() {
                u.set_password_modal_open(false);
            }
        });
    }

    // ---- Dashboard Callbacks ----
    {
        let st = state.clone();
        let ui_w = ui_weak.clone();
        ui.on_filter_changed(move |idx| {
            let mut s = st.borrow_mut();
            s.desk_filter = idx;
            if let Some(u) = ui_w.upgrade() {
                sync_dashboard(&u, &s);
            }
        });
    }
    {
        let st = state.clone();
        let ui_w = ui_weak.clone();
        ui.on_desk_search_changed(move |q| {
            let mut s = st.borrow_mut();
            s.desk_search = q.to_string();
            if let Some(u) = ui_w.upgrade() {
                sync_dashboard(&u, &s);
            }
        });
    }
    {
        let st = state.clone();
        let ui_w = ui_weak.clone();
        ui.on_toggle_pin_recent(move |p| {
            let mut s = st.borrow_mut();
            if let Some(r) = s.library.recents.iter_mut().find(|r| r.path == p.as_str()) {
                r.pinned = !r.pinned;
            }
            s.library.recents.sort_by_key(|r| (!r.pinned, -r.last_opened));
            let _ = s.paths.save_library(&s.library);
            if let Some(u) = ui_w.upgrade() {
                sync_dashboard(&u, &s);
            }
        });
    }
    {
        let st = state.clone();
        let ui_w = ui_weak.clone();
        ui.on_remove_recent(move |p| {
            let mut s = st.borrow_mut();
            s.library.recents.retain(|r| r.path != p.as_str());
            s.thumbs.remove(p.as_str());
            s.failed_thumbs.remove(p.as_str());
            let _ = s.paths.save_library(&s.library);
            if let Some(u) = ui_w.upgrade() {
                sync_dashboard(&u, &s);
            }
        });
    }

    // ---- Notes & Lists Unified Card Grid + Sticky Wall Callbacks ----
    {
        let st = state.clone();
        let ui_w = ui_weak.clone();
        ui.on_notes_select_view(move |mode| {
            let mut s = st.borrow_mut();
            s.notes_view_mode = if mode == 4 { 3 } else { mode };
            s.inspector_kind = 0;
            if let Some(u) = ui_w.upgrade() {
                sync_notes_workspace(&u, &s);
                sync_inspector(&u, &s);
            }
        });
    }
    {
        let st = state.clone();
        let ui_w = ui_weak.clone();
        ui.on_notes_select_list(move |lid| {
            let mut s = st.borrow_mut();
            s.notes_view_mode = 6;
            s.notes_active_list_id = lid.to_string();
            if let Some(u) = ui_w.upgrade() {
                sync_notes_workspace(&u, &s);
            }
        });
    }
    {
        let st = state.clone();
        let ui_w = ui_weak.clone();
        ui.on_notes_select_tag(move |tg| {
            let mut s = st.borrow_mut();
            s.notes_view_mode = 7;
            s.notes_active_tag = tg.to_string();
            if let Some(u) = ui_w.upgrade() {
                sync_notes_workspace(&u, &s);
            }
        });
    }
    {
        let st = state.clone();
        let ui_w = ui_weak.clone();
        ui.on_notes_add_list(move |name| {
            let trimmed = name.trim();
            if trimmed.is_empty() {
                return;
            }
            let mut s = st.borrow_mut();
            let color_idx = s.library.task_lists.len() as i32;
            let list = TaskList::new(trimmed, color_idx);
            let lid = list.id.clone();
            s.library.task_lists.push(list);
            s.notes_view_mode = 6;
            s.notes_active_list_id = lid;
            let _ = s.paths.save_library(&s.library);
            if let Some(u) = ui_w.upgrade() {
                sync_notes_workspace(&u, &s);
                sync_active_task_collections(&u, &s);
            }
        });
    }
    {
        let st = state.clone();
        let ui_w = ui_weak.clone();
        ui.on_notes_remove_list(move |lid| {
            let mut s = st.borrow_mut();
            if s.library.task_lists.len() <= 1 {
                return;
            }
            s.library.task_lists.retain(|l| l.id != lid.as_str());
            let Some(fallback) = s.library.task_lists.first().map(|l| l.id.clone()) else {
                return;
            };
            for t in &mut s.library.tasks {
                if t.list_id == lid.as_str() {
                    t.list_id = fallback.clone();
                }
            }
            if s.notes_view_mode == 6 && s.notes_active_list_id == lid.as_str() {
                s.notes_view_mode = 0;
                s.notes_active_list_id = fallback.clone();
            }
            let _ = s.paths.save_library(&s.library);
            if let Some(u) = ui_w.upgrade() {
                if u.get_active_task_list_id().as_str() == lid.as_str() {
                    u.set_active_task_list_id(fallback.into());
                }
                sync_notes_workspace(&u, &s);
                sync_active_task_collections(&u, &s);
            }
        });
    }
    {
        let st = state.clone();
        let ui_w = ui_weak.clone();
        ui.on_notes_add_tag(move |name| {
            let trimmed = name.trim().trim_start_matches('#');
            if trimmed.is_empty() {
                return;
            }
            let mut s = st.borrow_mut();
            if !s.library.tags.iter().any(|t| t.eq_ignore_ascii_case(trimmed)) {
                s.library.tags.push(trimmed.to_string());
            }
            let _ = s.paths.save_library(&s.library);
            if let Some(u) = ui_w.upgrade() {
                sync_notes_workspace(&u, &s);
                sync_active_task_collections(&u, &s);
            }
        });
    }
    {
        let st = state.clone();
        let ui_w = ui_weak.clone();
        ui.on_notes_remove_tag(move |name| {
            let mut s = st.borrow_mut();
            s.library.tags.retain(|t| t != name.as_str());
            for t in &mut s.library.tasks {
                t.tags.retain(|x| x != name.as_str());
            }
            if s.notes_view_mode == 7 && s.notes_active_tag == name.as_str() {
                s.notes_view_mode = 0;
                s.notes_active_tag.clear();
            }
            let _ = s.paths.save_library(&s.library);
            if let Some(u) = ui_w.upgrade() {
                sync_notes_workspace(&u, &s);
                sync_active_task_collections(&u, &s);
            }
        });
    }
    {
        let st = state.clone();
        let ui_w = ui_weak.clone();
        ui.on_task_add_list(move |name| {
            let trimmed = name.trim();
            if trimmed.is_empty() {
                return;
            }
            let mut s = st.borrow_mut();
            let lid = if let Some(existing) = s.library.task_lists.iter().find(|l| l.name.eq_ignore_ascii_case(trimmed)) {
                existing.id.clone()
            } else {
                let color_idx = s.library.task_lists.len() as i32;
                let list = TaskList::new(trimmed, color_idx);
                let id = list.id.clone();
                s.library.task_lists.push(list);
                id
            };
            if let Some(tid) = s.active_task_id.clone() {
                if let Some(t) = s.library.tasks.iter_mut().find(|t| t.id == tid) {
                    t.list_id = lid.clone();
                    t.touch();
                }
            }
            let _ = s.paths.save_library(&s.library);
            if let Some(u) = ui_w.upgrade() {
                u.set_active_task_list_id(lid.into());
                u.set_active_note_dirty(true);
                sync_notes_workspace(&u, &s);
            }
        });
    }
    {
        let st = state.clone();
        let ui_w = ui_weak.clone();
        ui.on_task_add_tag(move |name| {
            let trimmed = name.trim().trim_start_matches('#');
            if trimmed.is_empty() {
                return;
            }
            let mut s = st.borrow_mut();
            let canonical = if let Some(existing) = s.library.tags.iter().find(|t| t.eq_ignore_ascii_case(trimmed)) {
                existing.clone()
            } else {
                s.library.tags.push(trimmed.to_string());
                trimmed.to_string()
            };
            if let Some(tid) = s.active_task_id.clone() {
                if let Some(t) = s.library.tasks.iter_mut().find(|t| t.id == tid) {
                    if !t.tags.iter().any(|x| x == &canonical) {
                        t.tags.push(canonical);
                    }
                    t.touch();
                }
            }
            let _ = s.paths.save_library(&s.library);
            if let Some(u) = ui_w.upgrade() {
                u.set_active_note_dirty(true);
                sync_notes_workspace(&u, &s);
                sync_active_task_collections(&u, &s);
            }
        });
    }
    {
        let st = state.clone();
        let ui_w = ui_weak.clone();
        ui.on_task_add(move |title| {
            let trimmed = title.trim();
            if trimmed.is_empty() {
                return;
            }
            let mut s = st.borrow_mut();
            let list_id = if s.notes_view_mode == 6 && !s.notes_active_list_id.is_empty() {
                s.notes_active_list_id.clone()
            } else {
                s.library.task_lists.first().map(|l| l.id.clone()).unwrap_or_default()
            };
            let due_date = match s.notes_view_mode {
                1 => today_iso(),
                2 => offset_iso(1),
                _ => String::new(),
            };
            let mut task = TaskItem::new(trimmed, list_id, due_date);
            if s.notes_view_mode == 7 && !s.notes_active_tag.is_empty() {
                task.tags.push(s.notes_active_tag.clone());
            }
            let tid = task.id.clone();
            s.library.tasks.insert(0, task);
            s.active_task_id = Some(tid);
            s.inspector_kind = 1;
            let _ = s.paths.save_library(&s.library);
            if let Some(u) = ui_w.upgrade() {
                sync_notes_workspace(&u, &s);
                sync_inspector(&u, &s);
            }
        });
    }
    {
        let st = state.clone();
        let ui_w = ui_weak.clone();
        ui.on_task_new(move || {
            let mut s = st.borrow_mut();
            let list_id = if s.notes_view_mode == 6 && !s.notes_active_list_id.is_empty() {
                s.notes_active_list_id.clone()
            } else {
                s.library.task_lists.first().map(|l| l.id.clone()).unwrap_or_default()
            };
            let due_date = match s.notes_view_mode {
                1 => today_iso(),
                _ => String::new(),
            };
            let mut task = TaskItem::new("", list_id, due_date);
            if s.notes_view_mode == 7 && !s.notes_active_tag.is_empty() {
                task.tags.push(s.notes_active_tag.clone());
            }
            let tid = task.id.clone();
            s.library.tasks.insert(0, task);
            s.active_task_id = Some(tid);
            s.inspector_kind = 1;
            let _ = s.paths.save_library(&s.library);
            if let Some(u) = ui_w.upgrade() {
                sync_notes_workspace(&u, &s);
                sync_inspector(&u, &s);
            }
        });
    }
    {
        let st = state.clone();
        let ui_w = ui_weak.clone();
        ui.on_task_select(move |tid| {
            let mut s = st.borrow_mut();
            s.active_task_id = Some(tid.to_string());
            s.inspector_kind = 1;
            if let Some(u) = ui_w.upgrade() {
                sync_inspector(&u, &s);
            }
        });
    }
    {
        let st = state.clone();
        let ui_w = ui_weak.clone();
        ui.on_task_toggle_done(move |tid| {
            let mut s = st.borrow_mut();
            let mut now_done = false;
            let mut found = false;
            if let Some(t) = s.library.tasks.iter_mut().find(|t| t.id == tid.as_str()) {
                t.done = !t.done;
                t.archived = t.done;
                now_done = t.done;
                found = true;
                t.touch();
            }
            if found {
                let _ = s.paths.save_library(&s.library);
                if let Some(u) = ui_w.upgrade() {
                    sync_notes_workspace(&u, &s);
                    if s.inspector_kind == 1 && s.active_task_id.as_deref() == Some(tid.as_str()) {
                        sync_active_task_collections(&u, &s);
                    }
                    show_toast(&u, &mut s, if now_done { "Completed task" } else { "Restored task" }, false);
                }
            }
        });
    }
    {
        let st = state.clone();
        let ui_w = ui_weak.clone();
        ui.on_task_restore_by_id(move |tid| {
            let mut s = st.borrow_mut();
            let mut found = false;
            if let Some(t) = s.library.tasks.iter_mut().find(|t| t.id == tid.as_str()) {
                t.archived = false;
                t.done = false;
                t.touch();
                found = true;
            }
            if found {
                let _ = s.paths.save_library(&s.library);
                if let Some(u) = ui_w.upgrade() {
                    sync_notes_workspace(&u, &s);
                    if s.inspector_kind == 1 && s.active_task_id.as_deref() == Some(tid.as_str()) {
                        sync_active_task_collections(&u, &s);
                    }
                    show_toast(&u, &mut s, "Restored task", false);
                }
            }
        });
    }
    {
        let st = state.clone();
        let ui_w = ui_weak.clone();
        ui.on_task_save(move |title, desc, list_id, due| {
            let mut s = st.borrow_mut();
            if let Some(tid) = s.active_task_id.clone() {
                if let Some(t) = s.library.tasks.iter_mut().find(|t| t.id == tid) {
                    t.title = title.to_string();
                    t.description = desc.to_string();
                    t.list_id = list_id.to_string();
                    t.due_date = due.trim().to_string();
                    t.touch();
                }
                s.inspector_kind = 0;
                let _ = s.paths.save_library(&s.library);
                if let Some(u) = ui_w.upgrade() {
                    u.set_active_note_dirty(false);
                    sync_dashboard(&u, &s);
                    sync_notes_workspace(&u, &s);
                    sync_inspector(&u, &s);
                    show_toast(&u, &mut s, "Saved task", false);
                }
            }
        });
    }
    {
        let st = state.clone();
        let ui_w = ui_weak.clone();
        ui.on_task_toggle_tag(move |tag| {
            let mut s = st.borrow_mut();
            if let Some(tid) = s.active_task_id.clone() {
                if let Some(t) = s.library.tasks.iter_mut().find(|t| t.id == tid) {
                    if let Some(pos) = t.tags.iter().position(|x| x == tag.as_str()) {
                        t.tags.remove(pos);
                    } else {
                        t.tags.push(tag.to_string());
                    }
                    t.touch();
                }
                let _ = s.paths.save_library(&s.library);
                if let Some(u) = ui_w.upgrade() {
                    u.set_active_note_dirty(true);
                    sync_notes_workspace(&u, &s);
                    sync_active_task_collections(&u, &s);
                }
            }
        });
    }
    {
        let st = state.clone();
        let ui_w = ui_weak.clone();
        ui.on_task_due_preset(move |preset| {
            let mut s = st.borrow_mut();
            let due = match preset {
                1 => today_iso(),
                2 => offset_iso(1),
                3 => offset_iso(7),
                _ => String::new(),
            };
            if let Some(tid) = s.active_task_id.clone() {
                if let Some(t) = s.library.tasks.iter_mut().find(|t| t.id == tid) {
                    t.due_date = due.clone();
                    t.touch();
                }
                let _ = s.paths.save_library(&s.library);
                if let Some(u) = ui_w.upgrade() {
                    u.set_active_task_due(due.into());
                    u.set_active_note_dirty(true);
                    sync_notes_workspace(&u, &s);
                }
            }
        });
    }
    {
        let st = state.clone();
        let ui_w = ui_weak.clone();
        ui.on_subtask_add(move |text| {
            let trimmed = text.trim();
            if trimmed.is_empty() {
                return;
            }
            let mut s = st.borrow_mut();
            if let Some(tid) = s.active_task_id.clone() {
                if let Some(t) = s.library.tasks.iter_mut().find(|t| t.id == tid) {
                    t.subtasks.push(SubTask::new(trimmed));
                    t.touch();
                }
                let _ = s.paths.save_library(&s.library);
                if let Some(u) = ui_w.upgrade() {
                    sync_dashboard(&u, &s);
                    sync_notes_workspace(&u, &s);
                    sync_active_task_collections(&u, &s);
                }
            }
        });
    }
    {
        let st = state.clone();
        let ui_w = ui_weak.clone();
        ui.on_subtask_toggle(move |sid| {
            let mut s = st.borrow_mut();
            if let Some(tid) = s.active_task_id.clone() {
                if let Some(t) = s.library.tasks.iter_mut().find(|t| t.id == tid) {
                    if let Some(sub) = t.subtasks.iter_mut().find(|x| x.id == sid.as_str()) {
                        sub.done = !sub.done;
                    }
                    t.touch();
                }
                let _ = s.paths.save_library(&s.library);
                if let Some(u) = ui_w.upgrade() {
                    sync_dashboard(&u, &s);
                    sync_notes_workspace(&u, &s);
                    sync_active_task_collections(&u, &s);
                }
            }
        });
    }
    {
        let st = state.clone();
        let ui_w = ui_weak.clone();
        ui.on_card_subtask_toggle(move |tid, sid| {
            let mut s = st.borrow_mut();
            let mut found = false;
            if let Some(t) = s.library.tasks.iter_mut().find(|t| t.id == tid.as_str()) {
                if let Some(sub) = t.subtasks.iter_mut().find(|x| x.id == sid.as_str()) {
                    sub.done = !sub.done;
                    found = true;
                }
                if found {
                    t.touch();
                }
            }
            if found {
                let _ = s.paths.save_library(&s.library);
                if let Some(u) = ui_w.upgrade() {
                    sync_notes_workspace(&u, &s);
                    if s.inspector_kind == 1 && s.active_task_id.as_deref() == Some(tid.as_str()) {
                        sync_active_task_collections(&u, &s);
                    }
                }
            }
        });
    }
    {
        let st = state.clone();
        let ui_w = ui_weak.clone();
        ui.on_subtask_delete(move |sid| {
            let mut s = st.borrow_mut();
            if let Some(tid) = s.active_task_id.clone() {
                if let Some(t) = s.library.tasks.iter_mut().find(|t| t.id == tid) {
                    t.subtasks.retain(|x| x.id != sid.as_str());
                    t.touch();
                }
                let _ = s.paths.save_library(&s.library);
                if let Some(u) = ui_w.upgrade() {
                    sync_dashboard(&u, &s);
                    sync_notes_workspace(&u, &s);
                    sync_active_task_collections(&u, &s);
                }
            }
        });
    }
    {
        let st = state.clone();
        let ui_w = ui_weak.clone();
        ui.on_task_archive(move || {
            let mut s = st.borrow_mut();
            if let Some(tid) = s.active_task_id.clone() {
                if let Some(t) = s.library.tasks.iter_mut().find(|t| t.id == tid) {
                    t.archived = true;
                    t.done = true;
                    t.touch();
                }
                s.inspector_kind = 0;
                s.active_task_id = None;
                let _ = s.paths.save_library(&s.library);
                if let Some(u) = ui_w.upgrade() {
                    sync_notes_workspace(&u, &s);
                    sync_inspector(&u, &s);
                    show_toast(&u, &mut s, "Completed task", false);
                }
            }
        });
    }
    {
        let st = state.clone();
        let ui_w = ui_weak.clone();
        ui.on_task_restore(move || {
            let mut s = st.borrow_mut();
            if let Some(tid) = s.active_task_id.clone() {
                if let Some(t) = s.library.tasks.iter_mut().find(|t| t.id == tid) {
                    t.archived = false;
                    t.done = false;
                    t.touch();
                }
                let _ = s.paths.save_library(&s.library);
                if let Some(u) = ui_w.upgrade() {
                    sync_notes_workspace(&u, &s);
                    sync_active_task_collections(&u, &s);
                    show_toast(&u, &mut s, "Restored task", false);
                }
            }
        });
    }
    {
        let st = state.clone();
        let ui_w = ui_weak.clone();
        ui.on_task_archive_all_done(move || {
            let mut s = st.borrow_mut();
            let mut count = 0usize;
            for t in &mut s.library.tasks {
                if t.done && !t.archived {
                    t.archived = true;
                    t.touch();
                    count += 1;
                }
            }
            if count > 0 {
                let _ = s.paths.save_library(&s.library);
                if let Some(u) = ui_w.upgrade() {
                    sync_notes_workspace(&u, &s);
                    sync_inspector(&u, &s);
                    show_toast(&u, &mut s, format!("Archived {count} completed task(s)"), false);
                }
            }
        });
    }
    {
        let st = state.clone();
        let ui_w = ui_weak.clone();
        ui.on_task_clear_archive(move || {
            let mut s = st.borrow_mut();
            s.library.tasks.retain(|t| !(t.archived || t.done));
            if s.inspector_kind == 1 {
                s.inspector_kind = 0;
                s.active_task_id = None;
            }
            let _ = s.paths.save_library(&s.library);
            if let Some(u) = ui_w.upgrade() {
                sync_notes_workspace(&u, &s);
                sync_inspector(&u, &s);
                show_toast(&u, &mut s, "Cleared completed tasks", false);
            }
        });
    }
    {
        let st = state.clone();
        let ui_w = ui_weak.clone();
        ui.on_task_delete(move || {
            let mut s = st.borrow_mut();
            if let Some(tid) = s.active_task_id.take() {
                s.library.tasks.retain(|t| t.id != tid);
                s.inspector_kind = 0;
                let _ = s.paths.save_library(&s.library);
                if let Some(u) = ui_w.upgrade() {
                    sync_dashboard(&u, &s);
                    sync_notes_workspace(&u, &s);
                    sync_inspector(&u, &s);
                }
            }
        });
    }
    {
        let st = state.clone();
        let ui_w = ui_weak.clone();
        ui.on_task_delete_by_id(move |id| {
            let mut s = st.borrow_mut();
            let target = id.as_str();
            if s.library.tasks.iter().any(|t| t.id == target) {
                s.library.tasks.retain(|t| t.id != target);
                if s.active_task_id.as_deref() == Some(target) {
                    s.active_task_id = None;
                    s.inspector_kind = 0;
                }
                let _ = s.paths.save_library(&s.library);
                if let Some(u) = ui_w.upgrade() {
                    sync_dashboard(&u, &s);
                    sync_notes_workspace(&u, &s);
                    sync_inspector(&u, &s);
                    show_toast(&u, &mut s, "Deleted task", false);
                }
            }
        });
    }
    {
        let st = state.clone();
        let ui_w = ui_weak.clone();
        ui.on_new_note(move || {
            {
                let mut s = st.borrow_mut();
                let note = Note::new_text("Untitled Note", "");
                let id = note.id.clone();
                s.library.notes.insert(0, note);
                s.active_note_id = Some(id);
                s.notes_view_mode = 4;
                s.inspector_kind = 2;
                let _ = s.paths.save_library(&s.library);
                if let Some(u) = ui_w.upgrade() {
                    sync_dashboard(&u, &s);
                    sync_notes_workspace(&u, &s);
                    sync_inspector(&u, &s);
                }
            }
            if let Some(u) = ui_w.upgrade() {
                u.set_active_tab(2);
            }
        });
    }
    {
        let st = state.clone();
        let ui_w = ui_weak.clone();
        ui.on_new_sticky(move || {
            {
                let mut s = st.borrow_mut();
                let tone = ((s.library.notes.len() % 7) + 1) as i32; // cycle pastel/jewel tones 1..=7
                let note = Note::new_sticky("Sticky Note", "", tone);
                let id = note.id.clone();
                s.library.notes.insert(0, note);
                s.active_note_id = Some(id);
                s.notes_view_mode = 3;
                s.inspector_kind = 2;
                let _ = s.paths.save_library(&s.library);
                if let Some(u) = ui_w.upgrade() {
                    sync_dashboard(&u, &s);
                    sync_notes_workspace(&u, &s);
                    sync_inspector(&u, &s);
                }
            }
            if let Some(u) = ui_w.upgrade() {
                u.set_active_tab(2);
            }
        });
    }
    {
        let st = state.clone();
        let ui_w = ui_weak.clone();
        ui.on_new_checklist(move || {
            {
                let mut s = st.borrow_mut();
                let list_id = s.library.task_lists.first().map(|l| l.id.clone()).unwrap_or_default();
                let task = TaskItem::new("", list_id, today_iso());
                let tid = task.id.clone();
                s.library.tasks.insert(0, task);
                s.active_task_id = Some(tid);
                s.notes_view_mode = 0;
                s.inspector_kind = 1;
                let _ = s.paths.save_library(&s.library);
                if let Some(u) = ui_w.upgrade() {
                    sync_dashboard(&u, &s);
                    sync_notes_workspace(&u, &s);
                    sync_inspector(&u, &s);
                }
            }
            if let Some(u) = ui_w.upgrade() {
                u.set_active_tab(2);
            }
        });
    }
    {
        let st = state.clone();
        let ui_w = ui_weak.clone();
        ui.on_open_note(move |id| {
            {
                let mut s = st.borrow_mut();
                let id_str = id.as_str();
                if let Some(tid) = id_str.strip_prefix("task:") {
                    s.active_task_id = Some(tid.to_string());
                    s.notes_view_mode = 0;
                    s.inspector_kind = 1;
                } else if let Some(pos) = s.library.notes.iter().position(|n| n.id == id_str && n.kind == NoteKind::List) {
                    // Convert legacy NoteKind::List checklist into a TaskItem with live subtask checkboxes.
                    let note = s.library.notes.remove(pos);
                    let list_id = s.library.task_lists.first().map(|l| l.id.clone()).unwrap_or_default();
                    let mut task = TaskItem::new(note.title, list_id, today_iso());
                    task.description = note.body;
                    task.subtasks = note.items.into_iter().map(|it| SubTask { id: it.id, text: it.text, done: it.done }).collect();
                    let tid = task.id.clone();
                    s.library.tasks.insert(0, task);
                    s.active_task_id = Some(tid);
                    s.active_note_id = None;
                    s.notes_view_mode = 0;
                    s.inspector_kind = 1;
                    let _ = s.paths.save_library(&s.library);
                } else {
                    let is_sticky = s.library.notes.iter().find(|n| n.id == id_str).map(|n| n.is_sticky).unwrap_or(false);
                    s.active_note_id = Some(id_str.to_string());
                    s.inspector_kind = 2;
                    s.notes_view_mode = if is_sticky { 3 } else { 4 };
                }
                if let Some(u) = ui_w.upgrade() {
                    sync_dashboard(&u, &s);
                    sync_notes_workspace(&u, &s);
                    sync_inspector(&u, &s);
                }
            }
            if let Some(u) = ui_w.upgrade() {
                u.set_active_tab(2);
            }
        });
    }
    {
        let st = state.clone();
        let ui_w = ui_weak.clone();
        ui.on_note_save(move |title, body, tone| {
            let mut s = st.borrow_mut();
            if let Some(id) = s.active_note_id.clone() {
                if let Some(n) = s.library.notes.iter_mut().find(|n| n.id == id) {
                    n.title = title.to_string();
                    n.body = body.to_string();
                    n.tone = tone.clamp(0, 7);
                    n.touch();
                }
                s.inspector_kind = 0;
                let _ = s.paths.save_library(&s.library);
                if let Some(u) = ui_w.upgrade() {
                    u.set_active_note_dirty(false);
                    sync_dashboard(&u, &s);
                    sync_notes_workspace(&u, &s);
                    sync_inspector(&u, &s);
                    show_toast(&u, &mut s, "Saved note", false);
                }
            }
        });
    }
    {
        let st = state.clone();
        let ui_w = ui_weak.clone();
        ui.on_toggle_pin_note(move |id| {
            let mut s = st.borrow_mut();
            let id_str = id.as_str();
            if let Some(tid) = id_str.strip_prefix("task:") {
                if let Some(t) = s.library.tasks.iter_mut().find(|t| t.id == tid) {
                    t.touch();
                    if let Some(u) = ui_w.upgrade() {
                        show_toast(&u, &mut s, "Pinning checklists isn't available yet", false);
                    }
                }
                return;
            }
            if let Some(n) = s.library.notes.iter_mut().find(|n| n.id == id_str) {
                n.pinned = !n.pinned;
                n.touch();
                let _ = s.paths.save_library(&s.library);
                if let Some(u) = ui_w.upgrade() {
                    sync_dashboard(&u, &s);
                    sync_notes_workspace(&u, &s);
                    if s.active_note_id.as_deref() == Some(id_str) {
                        sync_inspector(&u, &s);
                    }
                }
            }
        });
    }
    {
        let st = state.clone();
        let ui_w = ui_weak.clone();
        ui.on_remove_note(move |id| {
            let mut s = st.borrow_mut();
            let id_str = id.as_str();
            if let Some(tid) = id_str.strip_prefix("task:") {
                if s.library.tasks.iter().any(|t| t.id == tid) {
                    s.library.tasks.retain(|t| t.id != tid);
                    if s.active_task_id.as_deref() == Some(tid) {
                        s.active_task_id = None;
                        s.inspector_kind = 0;
                    }
                    let _ = s.paths.save_library(&s.library);
                    if let Some(u) = ui_w.upgrade() {
                        sync_dashboard(&u, &s);
                        sync_notes_workspace(&u, &s);
                        sync_inspector(&u, &s);
                        show_toast(&u, &mut s, "Deleted checklist", false);
                    }
                }
                return;
            }
            if s.library.notes.iter().any(|n| n.id == id_str) {
                s.library.notes.retain(|n| n.id != id_str);
                if s.active_note_id.as_deref() == Some(id_str) {
                    s.active_note_id = None;
                    s.inspector_kind = 0;
                }
                let _ = s.paths.save_library(&s.library);
                if let Some(u) = ui_w.upgrade() {
                    sync_dashboard(&u, &s);
                    sync_notes_workspace(&u, &s);
                    sync_inspector(&u, &s);
                    show_toast(&u, &mut s, "Deleted note", false);
                }
            }
        });
    }
    {
        let st = state.clone();
        let ui_w = ui_weak.clone();
        ui.on_note_toggle_pin(move || {
            let mut s = st.borrow_mut();
            if let Some(id) = s.active_note_id.clone() {
                if let Some(n) = s.library.notes.iter_mut().find(|n| n.id == id) {
                    n.pinned = !n.pinned;
                    n.touch();
                }
                s.library.notes.sort_by_key(|n| (!n.pinned, -n.updated));
                let _ = s.paths.save_library(&s.library);
                if let Some(u) = ui_w.upgrade() {
                    sync_dashboard(&u, &s);
                    sync_notes_workspace(&u, &s);
                    sync_inspector(&u, &s);
                }
            }
        });
    }
    {
        let st = state.clone();
        let ui_w = ui_weak.clone();
        ui.on_note_delete(move || {
            let mut s = st.borrow_mut();
            if let Some(id) = s.active_note_id.take() {
                s.library.notes.retain(|n| n.id != id);
                s.inspector_kind = 0;
                let _ = s.paths.save_library(&s.library);
                if let Some(u) = ui_w.upgrade() {
                    sync_dashboard(&u, &s);
                    sync_notes_workspace(&u, &s);
                    sync_inspector(&u, &s);
                }
            }
        });
    }
    {
        let st = state.clone();
        let ui_w = ui_weak.clone();
        ui.on_note_delete_by_id(move |id| {
            let mut s = st.borrow_mut();
            let target = id.as_str();
            let removed = s.library.notes.iter().any(|n| n.id == target);
            if removed {
                s.library.notes.retain(|n| n.id != target);
                if s.active_note_id.as_deref() == Some(target) {
                    s.active_note_id = None;
                    s.inspector_kind = 0;
                }
                let _ = s.paths.save_library(&s.library);
                if let Some(u) = ui_w.upgrade() {
                    sync_dashboard(&u, &s);
                    sync_notes_workspace(&u, &s);
                    sync_inspector(&u, &s);
                    show_toast(&u, &mut s, "Deleted note", false);
                }
            }
        });
    }
    {
        let st = state.clone();
        let ui_w = ui_weak.clone();
        ui.on_notes_close_inspector(move || {
            let mut s = st.borrow_mut();
            s.inspector_kind = 0;
            if let Some(u) = ui_w.upgrade() {
                sync_inspector(&u, &s);
            }
        });
    }

    // ---- Viewer Navigation, Multi-Page Modes, Drag Pan & Zoom (40%–500%) ----
    let start_scroll_timer = {
        let st = state.clone();
        let w = worker.clone();
        let rc = req_counter.clone();
        let ui_w = ui_weak.clone();
        Rc::new(move || {
            let st_t = st.clone();
            let w_t = w.clone();
            let rc_t = rc.clone();
            let ui_t = ui_w.clone();
            st.borrow_mut().scroll_timer.start(TimerMode::Repeated, Duration::from_millis(16), move || {
                let Some(u_b) = ui_t.upgrade() else { return };
                let mut st_b = st_t.borrow_mut();
                if !st_b.scroll_active {
                    st_b.scroll_timer.stop();
                    return;
                }
                let cx = u_b.get_doc_content_x();
                let cy = u_b.get_doc_content_y();
                let rem_x = st_b.scroll_target_x - cx;
                let rem_y = st_b.scroll_target_y - cy;
                if rem_x.abs() < 0.6 && rem_y.abs() < 0.6 {
                    let tx = st_b.scroll_target_x;
                    let ty = st_b.scroll_target_y;
                    u_b.set_doc_content_x(tx);
                    u_b.set_doc_content_y(ty);
                    st_b.scroll_last_x = tx;
                    st_b.scroll_last_y = ty;
                    st_b.scroll_active = false;
                    st_b.scroll_timer.stop();
                    sync_current_page_from_scroll(&u_b, &mut st_b, tx, ty);
                    sync_visible_slices(&u_b, &mut st_b, false);
                    dispatch_visible_renders(&u_b, &mut st_b, &w_t, &rc_t);
                } else {
                    let alpha = 0.32_f32;
                    let nx = (cx + rem_x * alpha).clamp(st_b.scroll_min_x, 0.0);
                    let ny = (cy + rem_y * alpha).clamp(st_b.scroll_min_y, 0.0);
                    u_b.set_doc_content_x(nx);
                    u_b.set_doc_content_y(ny);
                    st_b.scroll_last_x = nx;
                    st_b.scroll_last_y = ny;
                    sync_current_page_from_scroll(&u_b, &mut st_b, nx, ny);
                    sync_visible_slices(&u_b, &mut st_b, false);
                }
            });
        })
    };

    let kick_smooth_scroll = {
        let st = state.clone();
        let w = worker.clone();
        let rc = req_counter.clone();
        let ui_w = ui_weak.clone();
        let start_timer = start_scroll_timer.clone();
        Rc::new(move |dx: f32, dy: f32| {
            let Some(u) = ui_w.upgrade() else { return };
            let should_start = {
                let mut s = st.borrow_mut();
                let cur_x = u.get_doc_content_x();
                let cur_y = u.get_doc_content_y();
                if !s.scroll_active {
                    s.scroll_target_x = cur_x;
                    s.scroll_target_y = cur_y;
                }
                s.scroll_target_x = (s.scroll_target_x + dx).clamp(s.scroll_min_x, 0.0);
                s.scroll_target_y = (s.scroll_target_y + dy).clamp(s.scroll_min_y, 0.0);
                if s.settings.reduce_motion || ((s.scroll_target_x - cur_x).abs() < 0.6 && (s.scroll_target_y - cur_y).abs() < 0.6) {
                    let (tx, ty) = (s.scroll_target_x, s.scroll_target_y);
                    set_scroll_instant(&u, &mut s, tx, ty);
                    false
                } else if !s.scroll_active {
                    s.scroll_active = true;
                    true
                } else {
                    false
                }
            };
            if should_start {
                start_timer();
            }
            schedule_visible_renders(&ui_w, &st, &w, &rc, 90);
        })
    };

    let smooth_goto_page = {
        let st = state.clone();
        let w = worker.clone();
        let rc = req_counter.clone();
        let ui_w = ui_weak.clone();
        let start_timer = start_scroll_timer.clone();
        Rc::new(move |page: u32| {
            let Some(u) = ui_w.upgrade() else { return };
            let max = st.borrow().doc_pages.len() as u32;
            if max == 0 || page >= max {
                return;
            }
            let should_start = {
                let mut s = st.borrow_mut();
                s.current_page = page;
                u.set_current_page(page as i32);
                u.set_doc_page_size(format_page_size(s.doc_pages.get(page as usize)).into());
                reveal_pill(&u, &mut s);
                let Some((tx, ty)) = target_scroll_for_page(&s, page) else {
                    return;
                };
                s.scroll_target_x = tx;
                s.scroll_target_y = ty;
                if s.settings.reduce_motion {
                    set_scroll_instant(&u, &mut s, tx, ty);
                    false
                } else if !s.scroll_active {
                    s.scroll_active = true;
                    true
                } else {
                    false
                }
            };
            if should_start {
                start_timer();
            }
            schedule_visible_renders(&ui_w, &st, &w, &rc, 100);
        })
    };

    {
        let st = state.clone();
        let go = smooth_goto_page.clone();
        ui.on_viewer_prev_page(move || {
            let cur = st.borrow().current_page;
            if cur > 0 {
                go(cur - 1);
            }
        });
    }
    {
        let st = state.clone();
        let go = smooth_goto_page.clone();
        ui.on_viewer_next_page(move || {
            let (cur, max) = {
                let s = st.borrow();
                (s.current_page, s.doc_pages.len() as u32)
            };
            if cur + 1 < max {
                go(cur + 1);
            }
        });
    }
    {
        let go = smooth_goto_page.clone();
        ui.on_viewer_goto_page(move |p| {
            if p >= 0 {
                go(p as u32);
            }
        });
    }
    {
        let st = state.clone();
        let w = worker.clone();
        let rc = req_counter.clone();
        let ui_w = ui_weak.clone();
        ui.on_viewer_set_view_mode(move |mode| {
            let Some(u) = ui_w.upgrade() else { return };
            let m = if mode == 1 { 1 } else { 0 };
            {
                let mut s = st.borrow_mut();
                if s.view_mode == m {
                    return;
                }
                let anchor_page = s.current_page;
                s.view_mode = m;
                s.settings.reader_horizontal = m == 1;
                let _ = s.paths.save_settings(&s.settings);
                u.set_view_mode(m);
                recompute_layout(&u, &mut s);
                if let Some((tx, ty)) = target_scroll_for_page(&s, anchor_page) {
                    set_scroll_instant(&u, &mut s, tx, ty);
                }
                sync_visible_slices(&u, &mut s, true);
                reveal_pill(&u, &mut s);
            }
            schedule_visible_renders(&ui_w, &st, &w, &rc, 20);
        });
    }
    {
        let st = state.clone();
        let w = worker.clone();
        let rc = req_counter.clone();
        let ui_w = ui_weak.clone();
        ui.on_viewer_viewport_resized(move |vw, vh| {
            let Some(u) = ui_w.upgrade() else { return };
            if vw < 20.0 || vh < 20.0 {
                return;
            }
            {
                let mut s = st.borrow_mut();
                if (s.last_viewport_w - vw).abs() < 1.0 && (s.last_viewport_h - vh).abs() < 1.0 {
                    return;
                }
                s.last_viewport_w = vw;
                s.last_viewport_h = vh;
                if s.active_doc.is_some() && !s.doc_pages.is_empty() {
                    recompute_layout(&u, &mut s);
                    sync_visible_slices(&u, &mut s, true);
                }
            }
            schedule_visible_renders(&ui_w, &st, &w, &rc, 60);
        });
    }
    {
        let st = state.clone();
        let w = worker.clone();
        let rc = req_counter.clone();
        let ui_w = ui_weak.clone();
        ui.on_viewer_zoom_in(move || {
            let Some(u) = ui_w.upgrade() else { return };
            let changed = {
                let mut s = st.borrow_mut();
                #[cfg(target_os = "windows")]
                {
                    s.zoom_anim_active = false;
                    s.zoom_anim_timer.stop();
                }
                let step = if s.zoom_pct < 200 { 25.0 } else { 50.0 };
                let target = s.zoom_f + step;
                let (sx, sy) = (s.last_viewport_w * 0.5, s.last_viewport_h * 0.5);
                cancel_renders_for_zoom(&mut s, &w);
                reveal_pill(&u, &mut s);
                apply_zoom_anchored(&u, &mut s, target, sx, sy)
            };
            if changed {
                schedule_visible_renders(&ui_w, &st, &w, &rc, ZOOM_SETTLE_DEBOUNCE_MS);
            } else {
                st.borrow_mut().zoom_settling = false;
            }
        });
    }
    {
        let st = state.clone();
        let w = worker.clone();
        let rc = req_counter.clone();
        let ui_w = ui_weak.clone();
        ui.on_viewer_zoom_out(move || {
            let Some(u) = ui_w.upgrade() else { return };
            let changed = {
                let mut s = st.borrow_mut();
                #[cfg(target_os = "windows")]
                {
                    s.zoom_anim_active = false;
                    s.zoom_anim_timer.stop();
                }
                let step = if s.zoom_pct <= 200 { 25.0 } else { 50.0 };
                let target = s.zoom_f - step;
                let (sx, sy) = (s.last_viewport_w * 0.5, s.last_viewport_h * 0.5);
                cancel_renders_for_zoom(&mut s, &w);
                reveal_pill(&u, &mut s);
                apply_zoom_anchored(&u, &mut s, target, sx, sy)
            };
            if changed {
                schedule_visible_renders(&ui_w, &st, &w, &rc, ZOOM_SETTLE_DEBOUNCE_MS);
            } else {
                st.borrow_mut().zoom_settling = false;
            }
        });
    }
    {
        let st = state.clone();
        let w = worker.clone();
        let rc = req_counter.clone();
        let ui_w = ui_weak.clone();
        ui.on_viewer_zoom_reset(move || {
            let Some(u) = ui_w.upgrade() else { return };
            let changed = {
                let mut s = st.borrow_mut();
                #[cfg(target_os = "windows")]
                {
                    s.zoom_anim_active = false;
                    s.zoom_anim_timer.stop();
                }
                let target = s.settings.default_zoom_pct.clamp(MIN_ZOOM_PCT, MAX_ZOOM_PCT) as f32;
                let (sx, sy) = (s.last_viewport_w * 0.5, s.last_viewport_h * 0.5);
                cancel_renders_for_zoom(&mut s, &w);
                reveal_pill(&u, &mut s);
                apply_zoom_anchored(&u, &mut s, target, sx, sy)
            };
            if changed {
                schedule_visible_renders(&ui_w, &st, &w, &rc, ZOOM_SETTLE_DEBOUNCE_MS);
            } else {
                st.borrow_mut().zoom_settling = false;
            }
        });
    }
    {
        let st = state.clone();
        ui.on_viewer_cursor_moved(move |cx, cy| {
            let mut s = st.borrow_mut();
            s.last_cursor_canvas_x = cx;
            s.last_cursor_canvas_y = cy;
        });
    }
    {
        let st = state.clone();
        let w = worker.clone();
        let rc = req_counter.clone();
        let ui_w = ui_weak.clone();
        #[cfg(target_os = "windows")]
        ui.on_viewer_zoom_at(move |delta_y, screen_x, screen_y, vw, vh| {
            let Some(u) = ui_w.upgrade() else { return };
            if delta_y.abs() < f32::EPSILON {
                return;
            }
            let clamped_dy = delta_y.clamp(-120.0, 120.0);
            // Windows Precision Touchpad pinch sends fine fractional WM_MOUSEWHEEL deltas
            // (typically |delta_y| < 30); apply those immediately frame-by-frame with 90ms
            // debounced re-rasterization. Discrete mouse wheel notches (|delta_y| >= 30)
            // animate smoothly toward the accumulated target anchored under the cursor.
            if clamped_dy.abs() < 30.0 {
                let changed = {
                    let mut s = st.borrow_mut();
                    s.zoom_anim_active = false;
                    s.zoom_anim_timer.stop();
                    s.last_viewport_w = vw;
                    s.last_viewport_h = vh;
                    s.last_cursor_canvas_x = screen_x;
                    s.last_cursor_canvas_y = screen_y;
                    let factor = (clamped_dy / 220.0).exp();
                    let target = s.zoom_f * factor;
                    cancel_renders_for_zoom(&mut s, &w);
                    reveal_pill(&u, &mut s);
                    apply_zoom_anchored(&u, &mut s, target, screen_x, screen_y)
                };
                if changed {
                    schedule_visible_renders(&ui_w, &st, &w, &rc, ZOOM_SETTLE_DEBOUNCE_MS);
                } else {
                    st.borrow_mut().zoom_settling = false;
                }
                return;
            }

            let should_start = {
                let mut s = st.borrow_mut();
                s.last_viewport_w = vw;
                s.last_viewport_h = vh;
                s.last_cursor_canvas_x = screen_x;
                s.last_cursor_canvas_y = screen_y;
                s.zoom_anchor_x = screen_x;
                s.zoom_anchor_y = screen_y;
                let base = if s.zoom_anim_active { s.zoom_target_f } else { s.zoom_f };
                let factor = (clamped_dy / 280.0).exp();
                s.zoom_target_f = (base * factor).clamp(MIN_ZOOM_PCT as f32, MAX_ZOOM_PCT as f32);
                cancel_renders_for_zoom(&mut s, &w);
                reveal_pill(&u, &mut s);
                if s.settings.reduce_motion {
                    s.zoom_anim_active = false;
                    s.zoom_anim_timer.stop();
                    let target = s.zoom_target_f;
                    let changed = apply_zoom_anchored(&u, &mut s, target, screen_x, screen_y);
                    if !changed {
                        s.zoom_settling = false;
                    }
                    drop(s);
                    if changed {
                        schedule_visible_renders(&ui_w, &st, &w, &rc, ZOOM_SETTLE_DEBOUNCE_MS);
                    }
                    return;
                }
                if (s.zoom_target_f - s.zoom_f).abs() < 0.05 {
                    s.zoom_settling = false;
                    false
                } else if !s.zoom_anim_active {
                    s.zoom_anim_active = true;
                    true
                } else {
                    false
                }
            };
            if should_start {
                let st_t = st.clone();
                let w_t = w.clone();
                let rc_t = rc.clone();
                let ui_t = ui_w.clone();
                st.borrow_mut().zoom_anim_timer.start(TimerMode::Repeated, Duration::from_millis(16), move || {
                    let Some(u_b) = ui_t.upgrade() else { return };
                    let settled = {
                        let mut s = st_t.borrow_mut();
                        if !s.zoom_anim_active {
                            s.zoom_anim_timer.stop();
                            return;
                        }
                        let cur = s.zoom_f;
                        let target = s.zoom_target_f;
                        let rem = target - cur;
                        let ax = s.zoom_anchor_x.clamp(0.0, s.last_viewport_w.max(100.0));
                        let ay = s.zoom_anchor_y.clamp(0.0, s.last_viewport_h.max(100.0));
                        if rem.abs() < 0.25 {
                            s.zoom_anim_active = false;
                            s.zoom_anim_timer.stop();
                            apply_zoom_anchored(&u_b, &mut s, target, ax, ay);
                            true
                        } else {
                            let next = cur + rem * 0.35;
                            apply_zoom_anchored(&u_b, &mut s, next, ax, ay);
                            false
                        }
                    };
                    if settled {
                        schedule_visible_renders(&ui_t, &st_t, &w_t, &rc_t, ZOOM_SETTLE_DEBOUNCE_MS);
                    }
                });
            }
        });
        #[cfg(not(target_os = "windows"))]
        ui.on_viewer_zoom_at(move |delta_y, screen_x, screen_y, vw, vh| {
            let Some(u) = ui_w.upgrade() else { return };
            if delta_y.abs() < f32::EPSILON {
                return;
            }
            let changed = {
                let mut s = st.borrow_mut();
                s.last_viewport_w = vw;
                s.last_viewport_h = vh;
                s.last_cursor_canvas_x = screen_x;
                s.last_cursor_canvas_y = screen_y;
                let clamped_dy = delta_y.clamp(-120.0, 120.0);
                let factor = (clamped_dy / 220.0).exp();
                let target = s.zoom_f * factor;
                cancel_renders_for_zoom(&mut s, &w);
                reveal_pill(&u, &mut s);
                apply_zoom_anchored(&u, &mut s, target, screen_x, screen_y)
            };
            if changed {
                schedule_visible_renders(&ui_w, &st, &w, &rc, ZOOM_SETTLE_DEBOUNCE_MS);
            } else {
                st.borrow_mut().zoom_settling = false;
            }
        });
    }
    {
        let st = state.clone();
        let kick = kick_smooth_scroll.clone();
        ui.on_viewer_smooth_scroll(move |dx, dy, vw, vh| {
            {
                let mut s = st.borrow_mut();
                s.last_viewport_w = vw;
                s.last_viewport_h = vh;
            }
            kick(dx, dy);
        });
    }
    {
        let st = state.clone();
        let ui_w = ui_weak.clone();
        ui.on_viewer_pan_begin(move || {
            let mut s = st.borrow_mut();
            s.dragging = true;
            s.scroll_active = false;
            s.scroll_timer.stop();
            if let Some(u) = ui_w.upgrade() {
                let cx = u.get_doc_content_x();
                let cy = u.get_doc_content_y();
                s.scroll_target_x = cx;
                s.scroll_target_y = cy;
                s.scroll_last_x = cx;
                s.scroll_last_y = cy;
            }
        });
    }
    {
        let st = state.clone();
        let ui_w = ui_weak.clone();
        ui.on_viewer_pan_delta(move |dx, dy| {
            let Some(u) = ui_w.upgrade() else { return };
            let mut s = st.borrow_mut();
            if !s.dragging {
                return;
            }
            let nx = u.get_doc_content_x() + dx;
            let ny = u.get_doc_content_y() + dy;
            set_scroll_instant(&u, &mut s, nx, ny);
        });
    }
    {
        let st = state.clone();
        let w = worker.clone();
        let rc = req_counter.clone();
        let ui_w = ui_weak.clone();
        ui.on_viewer_pan_end(move || {
            st.borrow_mut().dragging = false;
            schedule_visible_renders(&ui_w, &st, &w, &rc, 40);
        });
    }
    {
        let st = state.clone();
        let ui_w = ui_weak.clone();
        ui.on_viewer_reveal_pill(move || {
            if let Some(u) = ui_w.upgrade() {
                reveal_pill(&u, &mut st.borrow_mut());
            }
        });
    }
    {
        let st = state.clone();
        let ui_w = ui_weak.clone();
        ui.on_viewer_hud_hover_changed(move |hovered| {
            let Some(u) = ui_w.upgrade() else { return };
            let mut s = st.borrow_mut();
            s.hud_hovered = hovered;
            if hovered {
                s.pill_hide_timer.stop();
                u.set_pill_visible(true);
            } else {
                reveal_pill(&u, &mut s);
            }
        });
    }
    {
        let st = state.clone();
        let ui_w = ui_weak.clone();
        ui.on_viewer_toggle_dark_canvas(move || {
            let dark_canvas = {
                let mut s = st.borrow_mut();
                s.settings.reader_dark_canvas = !s.settings.reader_dark_canvas;
                let _ = s.paths.save_settings(&s.settings);
                s.settings.reader_dark_canvas
            };
            if let Some(u) = ui_w.upgrade() {
                u.set_reader_dark_canvas(dark_canvas);
                reveal_pill(&u, &mut st.borrow_mut());
            }
        });
    }
    {
        let ui_w = ui_weak.clone();
        ui.on_viewer_open_find(move || {
            let Some(u) = ui_w.upgrade() else { return };
            if u.get_doc_kind_id() == 3 {
                return;
            }
            u.set_viewer_search_open(true);
            u.set_viewer_comments_open(false);
        });
    }
    {
        let st = state.clone();
        let w = worker.clone();
        let rc = req_counter.clone();
        let ui_w = ui_weak.clone();
        ui.on_viewer_scrollbar_jump(move |frac| {
            let Some(u) = ui_w.upgrade() else { return };
            let f = frac.clamp(0.0, 1.0);
            {
                let mut s = st.borrow_mut();
                if s.view_mode == 1 {
                    let nx = s.scroll_min_x * f;
                    set_scroll_instant(&u, &mut s, nx, u.get_doc_content_y());
                } else {
                    let ny = s.scroll_min_y * f;
                    set_scroll_instant(&u, &mut s, u.get_doc_content_x(), ny);
                }
                reveal_pill(&u, &mut s);
            }
            schedule_visible_renders(&ui_w, &st, &w, &rc, 40);
        });
    }
    {
        let st = state.clone();
        let w = worker.clone();
        let rc = req_counter.clone();
        let ui_w = ui_weak.clone();
        let start_timer = start_scroll_timer.clone();
        ui.on_viewer_scrollbar_smooth_jump(move |frac| {
            let Some(u) = ui_w.upgrade() else { return };
            let f = frac.clamp(0.0, 1.0);
            let should_start = {
                let mut s = st.borrow_mut();
                reveal_thumb(&u, &mut s);
                reveal_pill(&u, &mut s);
                if s.view_mode == 1 {
                    s.scroll_target_x = (s.scroll_min_x * f).clamp(s.scroll_min_x, 0.0);
                    s.scroll_target_y = u.get_doc_content_y();
                } else {
                    s.scroll_target_x = u.get_doc_content_x();
                    s.scroll_target_y = (s.scroll_min_y * f).clamp(s.scroll_min_y, 0.0);
                }
                if s.settings.reduce_motion {
                    let (tx, ty) = (s.scroll_target_x, s.scroll_target_y);
                    set_scroll_instant(&u, &mut s, tx, ty);
                    false
                } else if !s.scroll_active {
                    s.scroll_active = true;
                    true
                } else {
                    false
                }
            };
            if should_start {
                start_timer();
            } else {
                schedule_visible_renders(&ui_w, &st, &w, &rc, 40);
            }
        });
    }
    {
        let st = state.clone();
        let ui_w = ui_weak.clone();
        ui.on_viewer_thumb_drag_begin(move || {
            let Some(u) = ui_w.upgrade() else { return };
            let mut s = st.borrow_mut();
            s.thumb_dragging = true;
            s.scroll_active = false;
            s.scroll_timer.stop();
            s.thumb_hide_timer.stop();
            s.thumb_preview_timer.stop();
            u.set_thumb_visible(true);
            u.set_thumb_preview_visible(true);
            let page = s.current_page;
            sync_thumb_preview(&u, &mut s, page);
        });
    }
    {
        let st = state.clone();
        let w = worker.clone();
        let rc = req_counter.clone();
        let ui_w = ui_weak.clone();
        ui.on_viewer_thumb_scrub(move |frac| {
            let Some(u) = ui_w.upgrade() else { return };
            let f = frac.clamp(0.0, 1.0);
            let need_thumb = {
                let mut s = st.borrow_mut();
                let ny = (s.scroll_min_y * f).clamp(s.scroll_min_y, 0.0);
                let cx = u.get_doc_content_x();
                s.scroll_target_x = cx;
                s.scroll_target_y = ny;
                s.scroll_last_x = cx;
                s.scroll_last_y = ny;
                u.set_doc_content_y(ny);
                sync_current_page_from_scroll(&u, &mut s, cx, ny);
                sync_visible_slices(&u, &mut s, false);
                let page = s.current_page;
                sync_thumb_preview(&u, &mut s, page);
                reveal_pill(&u, &mut s);
                let doc_info = s.active_doc.as_ref().map(|d| (d.id, d.kind));
                if let Some((doc_id, doc_kind)) = doc_info {
                    if !s.page_cache.has_exact(doc_id, page, 50) && s.page_cache.best_image(doc_id, page, 50).is_none() {
                        let rot = doc_page_rotation(&s, page);
                        s.doc_pages.get(page as usize).map(|p| (doc_id, doc_kind, page, p.width, p.height, rot))
                    } else {
                        None
                    }
                } else {
                    None
                }
            };
            if let Some((doc_id, kind, page, pw, ph, rotation_deg)) = need_thumb {
                let scale = raster_scale_for_page(50, pw, ph).min(0.45);
                let req_id = rc.fetch_add(1, Ordering::Relaxed) + 1;
                let epoch = w.bump_render_epoch();
                w.send(WorkerJob::RenderPage { doc_id, page, scale, zoom_bucket: 50, request_id: req_id, epoch, kind, rotation_deg });
            }
            schedule_visible_renders(&ui_w, &st, &w, &rc, 60);
        });
    }
    {
        let st = state.clone();
        let w = worker.clone();
        let rc = req_counter.clone();
        let ui_w = ui_weak.clone();
        ui.on_viewer_thumb_drag_end(move || {
            let Some(u) = ui_w.upgrade() else { return };
            {
                let mut s = st.borrow_mut();
                s.thumb_dragging = false;
                let weak_p = u.as_weak();
                s.thumb_preview_timer.start(TimerMode::SingleShot, Duration::from_millis(400), move || {
                    if let Some(w_ui) = weak_p.upgrade() {
                        UI_CTX.with(|slot| {
                            if let Some(ctx) = slot.borrow().as_ref() {
                                if ctx.state.borrow().thumb_dragging {
                                    return;
                                }
                            }
                            w_ui.set_thumb_preview_visible(false);
                        });
                    }
                });
                reveal_thumb(&u, &mut s);
            }
            schedule_visible_renders(&ui_w, &st, &w, &rc, 30);
        });
    }
    {
        let st = state.clone();
        let ui_w = ui_weak.clone();
        ui.on_viewer_thumb_hover_changed(move |hovered| {
            let Some(u) = ui_w.upgrade() else { return };
            let mut s = st.borrow_mut();
            s.thumb_hovered = hovered;
            if hovered {
                s.thumb_hide_timer.stop();
                u.set_thumb_visible(true);
            } else {
                reveal_thumb(&u, &mut s);
            }
        });
    }
    {
        let st = state.clone();
        let kick = kick_smooth_scroll.clone();
        let go = smooth_goto_page.clone();
        ui.on_viewer_key_nav(move |key, shift| {
            let (mode, vh, cur, max, can_pan_x) = {
                let s = st.borrow();
                (s.view_mode, s.last_viewport_h.max(200.0), s.current_page, s.doc_pages.len() as u32, s.scroll_min_x < -1.0)
            };
            match key.as_str() {
                "up" => kick(0.0, 110.0),
                "down" => kick(0.0, -110.0),
                "left" => {
                    if mode == 1 {
                        if cur > 0 {
                            go(cur - 1);
                        }
                    } else if can_pan_x {
                        kick(110.0, 0.0);
                    } else if cur > 0 {
                        go(cur - 1);
                    }
                }
                "right" => {
                    if mode == 1 {
                        if cur + 1 < max {
                            go(cur + 1);
                        }
                    } else if can_pan_x {
                        kick(-110.0, 0.0);
                    } else if cur + 1 < max {
                        go(cur + 1);
                    }
                }
                "pageup" => {
                    if mode == 1 {
                        if cur > 0 {
                            go(cur - 1);
                        }
                    } else {
                        kick(0.0, vh * 0.85);
                    }
                }
                "pagedown" => {
                    if mode == 1 {
                        if cur + 1 < max {
                            go(cur + 1);
                        }
                    } else {
                        kick(0.0, -vh * 0.85);
                    }
                }
                "space" => {
                    if mode == 1 {
                        if shift {
                            if cur > 0 {
                                go(cur - 1);
                            }
                        } else if cur + 1 < max {
                            go(cur + 1);
                        }
                    } else {
                        kick(0.0, if shift { vh * 0.8 } else { -vh * 0.8 });
                    }
                }
                "home" => {
                    if max > 0 {
                        go(0);
                    }
                }
                "end" => {
                    if max > 0 {
                        go(max - 1);
                    }
                }
                _ => {}
            }
        });
    }

    // ---- PDF Page Operations & Undo/Redo ----
    let trigger_refresh = {
        let st = state.clone();
        let w = worker.clone();
        let rc = req_counter.clone();
        move || {
            let s = st.borrow();
            if let Some(doc) = s.active_doc.as_ref() {
                let bucket = zoom_bucket(s.zoom_pct);
                let (pw, ph) = s.doc_pages.get(s.current_page as usize).map(|p| (p.width, p.height)).unwrap_or((612.0, 792.0));
                let scale = raster_scale_for_page(bucket, pw, ph);
                let req_id = rc.fetch_add(1, Ordering::Relaxed) + 1;
                let rotation_deg = doc_page_rotation(&s, s.current_page);
                w.send(WorkerJob::RefreshDocState {
                    doc_id: doc.id,
                    page: s.current_page,
                    scale,
                    zoom_bucket: bucket,
                    request_id: req_id,
                    rotation_deg,
                });
            }
        }
    };

    {
        let st = state.clone();
        let eng = engine.clone();
        let rf = trigger_refresh.clone();
        let w = worker.clone();
        let rc = req_counter.clone();
        let ui_w = ui_weak.clone();
        ui.on_viewer_rotate_cw(move || {
            let (doc_id, kind, page_0) = {
                let s = st.borrow();
                let Some(d) = s.active_doc.as_ref() else { return };
                (d.id, d.kind, s.current_page)
            };
            if kind == DocumentKind::Slides {
                if let Some(u) = ui_w.upgrade() {
                    let mut s = st.borrow_mut();
                    if let Some(ds) = s.deck_session.as_mut() {
                        ds.rotate_slides(&[page_0 as usize], 90);
                        let rot = ds.rotation_of(page_0 as usize);
                        sync_deck_state(&u, &mut s, &w, &rc, None);
                        show_toast(&u, &mut s, format!("Rotated slide 90° right ({rot}°)"), false);
                    } else {
                        show_toast(&u, &mut s, "Rotation is supported for .pptx files", true);
                    }
                }
                return;
            }
            if kind == DocumentKind::Word {
                if let Some(u) = ui_w.upgrade() {
                    let mut s = st.borrow_mut();
                    let next_deg = apply_word_page_rotation_delta(&mut s, page_0, 90);
                    s.page_cache.clear_page(doc_id, page_0);
                    u.set_doc_page_size(format_page_size(s.doc_pages.get(page_0 as usize)).into());
                    recompute_layout(&u, &mut s);
                    sync_visible_slices(&u, &mut s, true);
                    if u.get_page_manager_open() {
                        sync_page_manager(&u, &mut s);
                    }
                    dispatch_visible_renders(&u, &mut s, &w, &rc);
                    show_toast(&u, &mut s, format!("Rotated page 90° right ({next_deg}°)"), false);
                }
                return;
            }
            match eng.rotate_page(doc_id, page_0 + 1, 90) {
                Ok(_) => rf(),
                Err(e) => {
                    if let Some(u) = ui_w.upgrade() {
                        show_toast(&u, &mut st.borrow_mut(), e.to_string(), true);
                    }
                }
            }
        });
    }
    {
        let st = state.clone();
        let eng = engine.clone();
        let rf = trigger_refresh.clone();
        let w = worker.clone();
        let rc = req_counter.clone();
        let ui_w = ui_weak.clone();
        ui.on_viewer_rotate_ccw(move || {
            let (doc_id, kind, page_0) = {
                let s = st.borrow();
                let Some(d) = s.active_doc.as_ref() else { return };
                (d.id, d.kind, s.current_page)
            };
            if kind == DocumentKind::Slides {
                if let Some(u) = ui_w.upgrade() {
                    let mut s = st.borrow_mut();
                    if let Some(ds) = s.deck_session.as_mut() {
                        ds.rotate_slides(&[page_0 as usize], -90);
                        let rot = ds.rotation_of(page_0 as usize);
                        sync_deck_state(&u, &mut s, &w, &rc, None);
                        show_toast(&u, &mut s, format!("Rotated slide 90° left ({rot}°)"), false);
                    } else {
                        show_toast(&u, &mut s, "Rotation is supported for .pptx files", true);
                    }
                }
                return;
            }
            if kind == DocumentKind::Word {
                if let Some(u) = ui_w.upgrade() {
                    let mut s = st.borrow_mut();
                    let next_deg = apply_word_page_rotation_delta(&mut s, page_0, -90);
                    s.page_cache.clear_page(doc_id, page_0);
                    u.set_doc_page_size(format_page_size(s.doc_pages.get(page_0 as usize)).into());
                    recompute_layout(&u, &mut s);
                    sync_visible_slices(&u, &mut s, true);
                    if u.get_page_manager_open() {
                        sync_page_manager(&u, &mut s);
                    }
                    dispatch_visible_renders(&u, &mut s, &w, &rc);
                    show_toast(&u, &mut s, format!("Rotated page 90° left ({next_deg}°)"), false);
                }
                return;
            }
            match eng.rotate_page(doc_id, page_0 + 1, -90) {
                Ok(_) => rf(),
                Err(e) => {
                    if let Some(u) = ui_w.upgrade() {
                        show_toast(&u, &mut st.borrow_mut(), e.to_string(), true);
                    }
                }
            }
        });
    }
    {
        let st = state.clone();
        let eng = engine.clone();
        let rf = trigger_refresh.clone();
        let w = worker.clone();
        let rc = req_counter.clone();
        let ui_w = ui_weak.clone();
        ui.on_viewer_toggle_orientation(move || {
            let (doc_id, kind, page_0) = {
                let s = st.borrow();
                let Some(d) = s.active_doc.as_ref() else { return };
                (d.id, d.kind, s.current_page)
            };
            if kind != DocumentKind::Word {
                return;
            }
            match eng.word_rotate_page(doc_id, page_0) {
                Ok(_) => {
                    let Some(u) = ui_w.upgrade() else { return };
                    if let Ok(info) = eng.document(doc_id) {
                        let mut s = st.borrow_mut();
                        // Immediately invalidate every cached page bitmap and thumbnail preview.
                        s.page_cache.clear_doc(doc_id);
                        s.pending_markups.retain(|(d, _, _, _)| *d != doc_id);
                        s.last_visible_key = None;
                        let new_len = info.pages.len() as u32;
                        s.word_page_rotations.retain(|&k, _| k < new_len);
                        let effective_pages = apply_word_rotations(&info.pages, &s.word_page_rotations);
                        let active_rots = s.word_page_rotations.clone();
                        if let Some(tab) = s.open_docs.iter_mut().find(|t| t.info.id == doc_id) {
                            tab.info = info.clone();
                            tab.pages = effective_pages.clone();
                            tab.word_page_rotations = active_rots;
                        }
                        s.doc_pages = effective_pages;
                        if !s.doc_pages.is_empty() && s.current_page >= s.doc_pages.len() as u32 {
                            s.current_page = s.doc_pages.len() as u32 - 1;
                        }
                        let cur = s.current_page;
                        sync_doc_meta(&u, &info);
                        u.set_doc_page_size(format_page_size(s.doc_pages.get(cur as usize)).into());
                        s.active_doc = Some(info);
                        sync_open_docs(&u, &s);
                        recompute_layout(&u, &mut s);
                        sync_visible_slices(&u, &mut s, true);
                        sync_thumb_preview(&u, &mut s, cur);
                        if u.get_page_manager_open() {
                            sync_page_manager(&u, &mut s);
                        }
                        dispatch_visible_renders(&u, &mut s, &w, &rc);
                        show_toast(&u, &mut s, "Toggled page orientation (Portrait / Landscape)", false);
                    } else {
                        st.borrow_mut().page_cache.clear_doc(doc_id);
                        rf();
                        show_toast(&u, &mut st.borrow_mut(), "Toggled page orientation (Portrait / Landscape)", false);
                    }
                }
                Err(e) => {
                    if let Some(u) = ui_w.upgrade() {
                        show_toast(&u, &mut st.borrow_mut(), e.to_string(), true);
                    }
                }
            }
        });
    }
    {
        let st = state.clone();
        let eng = engine.clone();
        let rf = trigger_refresh.clone();
        let w = worker.clone();
        let rc = req_counter.clone();
        let ui_w = ui_weak.clone();
        ui.on_viewer_duplicate_page(move || {
            let (doc_id, kind, p) = {
                let s = st.borrow();
                let Some(d) = s.active_doc.as_ref() else { return };
                (d.id, d.kind, s.current_page + 1)
            };
            if kind == DocumentKind::Slides {
                if let Some(u) = ui_w.upgrade() {
                    let mut s = st.borrow_mut();
                    let res = s.deck_session.as_mut().map(|ds| ds.duplicate_slide(p.saturating_sub(1) as usize));
                    match res {
                        Some(Ok(new_idx)) => {
                            s.current_page = new_idx as u32;
                            u.set_current_page(new_idx as i32);
                            sync_deck_state(&u, &mut s, &w, &rc, None);
                            show_toast(&u, &mut s, "Slide duplicated", false);
                        }
                        Some(Err(e)) => show_toast(&u, &mut s, e, true),
                        None => show_toast(&u, &mut s, "Slide editing requires a .pptx file", true),
                    }
                }
                return;
            }
            let res = if kind == DocumentKind::Word { eng.word_duplicate_page(doc_id, p.saturating_sub(1)) } else { eng.duplicate_page(doc_id, p) };
            match res {
                Ok(_) => {
                    rf();
                    if let Some(u) = ui_w.upgrade() {
                        show_toast(&u, &mut st.borrow_mut(), "Page duplicated", false);
                    }
                }
                Err(e) => {
                    if let Some(u) = ui_w.upgrade() {
                        show_toast(&u, &mut st.borrow_mut(), e.to_string(), true);
                    }
                }
            }
        });
    }
    {
        let st = state.clone();
        let eng = engine.clone();
        let rf = trigger_refresh.clone();
        let w = worker.clone();
        let rc = req_counter.clone();
        let ui_w = ui_weak.clone();
        ui.on_viewer_insert_blank_page(move || {
            let (doc_id, kind, page_0, pw, ph) = {
                let s = st.borrow();
                let Some(d) = s.active_doc.as_ref() else { return };
                let (w, h) = s.doc_pages.get(s.current_page as usize).map(|p| (p.width, p.height)).unwrap_or((612.0, 792.0));
                (d.id, d.kind, s.current_page, w, h)
            };
            if kind == DocumentKind::Slides {
                if let Some(u) = ui_w.upgrade() {
                    let mut s = st.borrow_mut();
                    let res = s.deck_session.as_mut().map(|ds| ds.add_blank_slide(page_0 as usize));
                    match res {
                        Some(Ok(new_idx)) => {
                            s.current_page = new_idx as u32;
                            u.set_current_page(new_idx as i32);
                            sync_deck_state(&u, &mut s, &w, &rc, None);
                            show_toast(&u, &mut s, "Added blank slide", false);
                        }
                        Some(Err(e)) => show_toast(&u, &mut s, e, true),
                        None => show_toast(&u, &mut s, "Slide editing requires a .pptx file", true),
                    }
                }
                return;
            }
            let res = if kind == DocumentKind::Word {
                eng.word_insert_blank_page(doc_id, page_0, pw, ph)
            } else {
                eng.insert_blank_page(doc_id, page_0 + 2)
            };
            match res {
                Ok(_) => {
                    rf();
                    if let Some(u) = ui_w.upgrade() {
                        show_toast(&u, &mut st.borrow_mut(), "Added blank page", false);
                    }
                }
                Err(e) => {
                    if let Some(u) = ui_w.upgrade() {
                        show_toast(&u, &mut st.borrow_mut(), e.to_string(), true);
                    }
                }
            }
        });
    }
    {
        let st = state.clone();
        let ui_w = ui_weak.clone();
        ui.on_viewer_open_page_manager(move || {
            let Some(u) = ui_w.upgrade() else { return };
            let should_open = {
                let mut s = st.borrow_mut();
                if s.active_doc.as_ref().is_some_and(|d| d.kind == DocumentKind::Slides) {
                    show_toast(&u, &mut s, "Slide organizing isn't supported for .pptx yet — Export PDF to organize", true);
                    false
                } else if s.doc_pages.len() <= 1 {
                    show_toast(&u, &mut s, "Cannot delete the only page", true);
                    false
                } else {
                    s.page_manager_selected.clear();
                    sync_page_manager(&u, &mut s);
                    start_skeleton_pulse(&u, &mut s);
                    true
                }
            };
            if should_open {
                u.set_page_manager_open(true);
            }
        });
    }
    {
        let st = state.clone();
        let ui_w = ui_weak.clone();
        ui.on_page_manager_toggle(move |idx| {
            let Some(u) = ui_w.upgrade() else { return };
            if idx < 0 {
                return;
            }
            let p = idx as u32;
            let mut s = st.borrow_mut();
            if !s.page_manager_selected.remove(&p) {
                s.page_manager_selected.insert(p);
            }
            sync_page_manager(&u, &mut s);
        });
    }
    {
        let st = state.clone();
        let ui_w = ui_weak.clone();
        ui.on_page_manager_select_all(move || {
            let Some(u) = ui_w.upgrade() else { return };
            let mut s = st.borrow_mut();
            s.page_manager_selected = (0..s.doc_pages.len() as u32).collect();
            sync_page_manager(&u, &mut s);
        });
    }
    {
        let st = state.clone();
        let ui_w = ui_weak.clone();
        ui.on_page_manager_clear(move || {
            let Some(u) = ui_w.upgrade() else { return };
            let mut s = st.borrow_mut();
            s.page_manager_selected.clear();
            sync_page_manager(&u, &mut s);
        });
    }
    {
        let st = state.clone();
        let eng = engine.clone();
        let rf = trigger_refresh.clone();
        let w = worker.clone();
        let rc = req_counter.clone();
        let ui_w = ui_weak.clone();
        ui.on_page_manager_delete_selected(move || {
            let Some(u) = ui_w.upgrade() else { return };
            let (doc_id, kind, pages_0based, pages_1based, count) = {
                let mut s = st.borrow_mut();
                let Some((doc_id, kind)) = s.active_doc.as_ref().map(|d| (d.id, d.kind)) else { return };
                let total = s.doc_pages.len();
                let sel_count = s.page_manager_selected.len();
                if sel_count == 0 {
                    return;
                }
                if sel_count >= total {
                    show_toast(&u, &mut s, "Keep at least 1 page in the document", true);
                    return;
                }
                let mut p0: Vec<u32> = s.page_manager_selected.iter().copied().collect();
                p0.sort_unstable();
                let p1: Vec<u32> = p0.iter().map(|&p| p + 1).collect();
                s.page_manager_selected.clear();
                (doc_id, kind, p0, p1, sel_count)
            };
            if kind == DocumentKind::Slides {
                let res = {
                    let mut s = st.borrow_mut();
                    let idxs: Vec<usize> = pages_0based.iter().map(|&p| p as usize).collect();
                    s.deck_session.as_mut().map(|ds| ds.delete_slides(&idxs))
                };
                match res {
                    Some(Ok(())) => {
                        u.set_page_manager_open(false);
                        let mut s = st.borrow_mut();
                        sync_deck_state(&u, &mut s, &w, &rc, None);
                        show_toast(&u, &mut s, format!("Deleted {count} slide(s)"), false);
                    }
                    Some(Err(e)) => show_toast(&u, &mut st.borrow_mut(), e, true),
                    None => show_toast(&u, &mut st.borrow_mut(), "Slide editing requires a .pptx file", true),
                }
                return;
            }
            let res = if kind == DocumentKind::Word { eng.word_delete_pages(doc_id, &pages_0based) } else { eng.delete_pages(doc_id, &pages_1based) };
            match res {
                Ok(_) => {
                    if kind == DocumentKind::Word {
                        remap_word_rotations_delete(&mut st.borrow_mut().word_page_rotations, &pages_0based);
                    }
                    u.set_page_manager_open(false);
                    rf();
                    show_toast(&u, &mut st.borrow_mut(), format!("Deleted {count} page(s)"), false);
                }
                Err(e) => {
                    show_toast(&u, &mut st.borrow_mut(), e.to_string(), true);
                }
            }
        });
    }
    {
        let st = state.clone();
        let eng = engine.clone();
        let rf = trigger_refresh.clone();
        let w = worker.clone();
        let rc = req_counter.clone();
        let ui_w = ui_weak.clone();
        ui.on_page_manager_rotate(move |deg| {
            let Some(u) = ui_w.upgrade() else { return };
            let (doc_id, kind, pages_0based, pages_1based) = {
                let s = st.borrow();
                let Some((doc_id, kind)) = s.active_doc.as_ref().map(|d| (d.id, d.kind)) else { return };
                let mut p0: Vec<u32> = s.page_manager_selected.iter().copied().collect();
                p0.sort_unstable();
                if p0.is_empty() {
                    return;
                }
                let p1: Vec<u32> = p0.iter().map(|&p| p + 1).collect();
                (doc_id, kind, p0, p1)
            };
            if kind == DocumentKind::Slides {
                let mut s = st.borrow_mut();
                let idxs: Vec<usize> = pages_0based.iter().map(|&p| p as usize).collect();
                if let Some(ds) = s.deck_session.as_mut() {
                    ds.rotate_slides(&idxs, deg);
                    sync_deck_state(&u, &mut s, &w, &rc, None);
                    show_toast(&u, &mut s, format!("Rotated {} slide(s)", idxs.len()), false);
                } else {
                    show_toast(&u, &mut s, "Rotation requires a .pptx file", true);
                }
                return;
            }
            if kind == DocumentKind::Word {
                let mut s = st.borrow_mut();
                for &p in &pages_0based {
                    apply_word_page_rotation_delta(&mut s, p, deg);
                    s.page_cache.clear_page(doc_id, p);
                }
                let cur = s.current_page;
                u.set_doc_page_size(format_page_size(s.doc_pages.get(cur as usize)).into());
                recompute_layout(&u, &mut s);
                sync_visible_slices(&u, &mut s, true);
                sync_page_manager(&u, &mut s);
                dispatch_visible_renders(&u, &mut s, &w, &rc);
                // Ensure off-screen selected pages also re-render rotated thumbnails for the modal
                // without bumping the epoch (which would cancel the visible renders just queued).
                let epoch = w.current_render_epoch();
                for &p in &pages_0based {
                    let target_bucket = zoom_bucket(s.zoom_pct);
                    if s.page_cache.has_exact(doc_id, p, target_bucket) || s.page_cache.has_exact(doc_id, p, 50) {
                        continue;
                    }
                    if let Some(info) = s.doc_pages.get(p as usize) {
                        let scale = raster_scale_for_page(50, info.width, info.height).min(0.5);
                        let req_id = rc.fetch_add(1, Ordering::Relaxed) + 1;
                        let rot = doc_page_rotation(&s, p);
                        w.send(WorkerJob::RenderPage { doc_id, page: p, scale, zoom_bucket: 50, request_id: req_id, epoch, kind, rotation_deg: rot });
                    }
                }
                show_toast(&u, &mut s, format!("Rotated {} page(s)", pages_0based.len()), false);
                return;
            }
            match eng.rotate_pages(doc_id, &pages_1based, deg) {
                Ok(_) => {
                    rf();
                    let mut s = st.borrow_mut();
                    s.page_cache.clear_doc(doc_id);
                    sync_page_manager(&u, &mut s);
                    show_toast(&u, &mut s, format!("Rotated {} page(s)", pages_1based.len()), false);
                }
                Err(e) => show_toast(&u, &mut st.borrow_mut(), e.to_string(), true),
            }
        });
    }
    {
        let st = state.clone();
        let eng = engine.clone();
        let rf = trigger_refresh.clone();
        let w = worker.clone();
        let rc = req_counter.clone();
        let ui_w = ui_weak.clone();
        ui.on_page_manager_move(move |delta| {
            let Some(u) = ui_w.upgrade() else { return };
            let (doc_id, kind, total, pages_1based, to_1based, next_sel) = {
                let s = st.borrow();
                let Some((doc_id, kind)) = s.active_doc.as_ref().map(|d| (d.id, d.kind)) else { return };
                let total = s.doc_pages.len();
                let mut pages: Vec<u32> = s.page_manager_selected.iter().map(|&p| p + 1).collect();
                pages.sort_unstable();
                let (Some(&first_p), Some(&last_p)) = (pages.first(), pages.last()) else {
                    return;
                };
                if total <= 1 {
                    return;
                }
                let first = first_p as usize;
                let last = last_p as usize;
                let k = pages.len();
                let insert_pos = if delta < 0 {
                    if first <= 1 {
                        return;
                    }
                    first - 2
                } else {
                    if last >= total {
                        return;
                    }
                    first.min(total - k)
                };
                let target = (insert_pos + 1) as u32;
                let new_sel: HashSet<u32> = (insert_pos..insert_pos + k).map(|i| i as u32).collect();
                (doc_id, kind, total, pages, target, new_sel)
            };
            if kind == DocumentKind::Slides {
                let mut s = st.borrow_mut();
                let sel_0: Vec<usize> = pages_1based.iter().map(|&p| (p - 1) as usize).collect();
                let insert_pos = (to_1based as usize).saturating_sub(1);
                let res = s.deck_session.as_mut().map(|ds| ds.move_slides(&sel_0, insert_pos));
                match res {
                    Some(Ok(new_idxs)) => {
                        s.page_manager_selected = new_idxs.into_iter().map(|i| i as u32).collect();
                        sync_deck_state(&u, &mut s, &w, &rc, None);
                    }
                    Some(Err(e)) => show_toast(&u, &mut s, e, true),
                    None => show_toast(&u, &mut s, "Reordering requires a .pptx file", true),
                }
                return;
            }
            if kind == DocumentKind::Word {
                let selected_0: Vec<usize> = pages_1based.iter().map(|&p| (p - 1) as usize).collect();
                let insert_pos = (to_1based as usize).saturating_sub(1);
                let mut order: Vec<usize> = (0..total).collect();
                let mut rots = st.borrow().word_page_rotations.clone();
                let mut move_err = None;
                // Pass 1: move pages shifting right, from right to left so targets stay valid.
                for (i, &sel_page) in selected_0.iter().enumerate().rev() {
                    let target = (insert_pos + i).min(order.len().saturating_sub(1));
                    let Some(cur) = order.iter().position(|&x| x == sel_page) else { continue };
                    if cur < target {
                        if let Err(e) = eng.word_move_page(doc_id, cur as u32, target as u32) {
                            move_err = Some(e);
                            break;
                        }
                        let item = order.remove(cur);
                        order.insert(target, item);
                        remap_word_rotations_move(&mut rots, cur, target);
                    }
                }
                // Pass 2: move pages shifting left, from left to right.
                if move_err.is_none() {
                    for (i, &sel_page) in selected_0.iter().enumerate() {
                        let target = (insert_pos + i).min(order.len().saturating_sub(1));
                        let Some(cur) = order.iter().position(|&x| x == sel_page) else { continue };
                        if cur > target {
                            if let Err(e) = eng.word_move_page(doc_id, cur as u32, target as u32) {
                                move_err = Some(e);
                                break;
                            }
                            let item = order.remove(cur);
                            order.insert(target, item);
                            remap_word_rotations_move(&mut rots, cur, target);
                        }
                    }
                }
                if let Ok(info) = eng.document(doc_id) {
                    let mut s = st.borrow_mut();
                    s.word_page_rotations = rots;
                    s.doc_pages = apply_word_rotations(&info.pages, &s.word_page_rotations);
                    s.active_doc = Some(info);
                    if move_err.is_none() {
                        s.page_manager_selected = next_sel;
                    }
                    sync_page_manager(&u, &mut s);
                }
                rf();
                if let Some(e) = move_err {
                    show_toast(&u, &mut st.borrow_mut(), e.to_string(), true);
                }
            } else {
                match eng.move_pages(doc_id, &pages_1based, to_1based) {
                    Ok(_) => {
                        if let Ok(info) = eng.document(doc_id) {
                            let mut s = st.borrow_mut();
                            s.doc_pages = info.pages.clone();
                            s.active_doc = Some(info);
                            s.page_manager_selected = next_sel;
                            sync_page_manager(&u, &mut s);
                        }
                        rf();
                    }
                    Err(e) => show_toast(&u, &mut st.borrow_mut(), e.to_string(), true),
                }
            }
        });
    }
    {
        let st = state.clone();
        let eng = engine.clone();
        let rf = trigger_refresh.clone();
        let w = worker.clone();
        let rc = req_counter.clone();
        let ui_w = ui_weak.clone();
        ui.on_page_manager_drag_move(move |from_idx, to_idx| {
            let Some(u) = ui_w.upgrade() else { return };
            if from_idx == to_idx || from_idx < 0 || to_idx < 0 {
                return;
            }
            let (doc_id, kind, from_1, to_1) = {
                let s = st.borrow();
                let Some((doc_id, kind)) = s.active_doc.as_ref().map(|d| (d.id, d.kind)) else { return };
                let total = s.doc_pages.len() as i32;
                if from_idx >= total || to_idx >= total {
                    return;
                }
                (doc_id, kind, from_idx as u32 + 1, to_idx as u32 + 1)
            };
            if kind == DocumentKind::Slides {
                let mut s = st.borrow_mut();
                let res = s.deck_session.as_mut().map(|ds| ds.drag_move_slide((from_1 - 1) as usize, (to_1 - 1) as usize));
                match res {
                    Some(Ok(())) => {
                        s.page_manager_selected.clear();
                        sync_deck_state(&u, &mut s, &w, &rc, None);
                        show_toast(&u, &mut s, format!("Moved slide {} to position {}", from_1, to_1), false);
                    }
                    Some(Err(e)) => show_toast(&u, &mut s, e, true),
                    None => show_toast(&u, &mut s, "Reordering requires a .pptx file", true),
                }
                return;
            }
            let res =
                if kind == DocumentKind::Word { eng.word_move_page(doc_id, from_1 - 1, to_1 - 1) } else { eng.move_pages(doc_id, &[from_1], to_1) };
            match res {
                Ok(_) => {
                    if let Ok(info) = eng.document(doc_id) {
                        let mut s = st.borrow_mut();
                        if kind == DocumentKind::Word {
                            remap_word_rotations_move(&mut s.word_page_rotations, (from_1 - 1) as usize, (to_1 - 1) as usize);
                            s.doc_pages = apply_word_rotations(&info.pages, &s.word_page_rotations);
                        } else {
                            s.doc_pages = info.pages.clone();
                        }
                        s.active_doc = Some(info);
                        s.page_cache.clear_doc(doc_id);
                        s.page_manager_selected.clear();
                        sync_page_manager(&u, &mut s);
                        show_toast(&u, &mut s, format!("Moved page {} to position {}", from_1, to_1), false);
                    }
                    rf();
                }
                Err(e) => show_toast(&u, &mut st.borrow_mut(), e.to_string(), true),
            }
        });
    }
    {
        let st = state.clone();
        let w = worker.clone();
        ui.on_page_manager_extract(move || {
            let s = st.borrow();
            let Some(d) = s.active_doc.as_ref() else { return };
            let mut pages: Vec<u32> = s.page_manager_selected.iter().map(|&p| p + 1).collect();
            pages.sort_unstable();
            if pages.is_empty() {
                return;
            }
            let stem = doc_stem(&d.name);
            let is_word = d.kind == DocumentKind::Word;
            let ext = if is_word { "docx" } else { "pdf" };
            w.send(WorkerJob::PickExtractDestination {
                doc_id: d.id,
                is_word,
                pages_1based: pages,
                suggested_name: format!("{stem}_extracted.{ext}"),
                preferred_folder: doc_preferred_folder(&s),
            });
        });
    }
    // ---- Merge PDF (always uses the currently open PDF as base) ----
    {
        let st = state.clone();
        let w = worker.clone();
        let ui_w = ui_weak.clone();
        ui.on_viewer_open_merge_pdfs(move || {
            let Some(u) = ui_w.upgrade() else { return };
            let merge_args = {
                let s = st.borrow();
                let Some(d) = s.active_doc.as_ref() else { return };
                if d.kind == DocumentKind::Slides {
                    drop(s);
                    show_toast(&u, &mut st.borrow_mut(), "Merging isn't supported for .pptx yet — Export PDF to merge", true);
                    return;
                }
                if d.kind == DocumentKind::Word {
                    let folder = doc_preferred_folder(&s);
                    let doc_id = d.id;
                    drop(s);
                    w.send(WorkerJob::PickMergeWord { doc_id, current_folder: folder });
                    return;
                }
                let base_path = s.active_doc_path.clone().or_else(|| d.path.clone()).unwrap_or_default();
                if base_path.is_empty() { None } else { Some((base_path, doc_stem(&d.name), doc_preferred_folder(&s))) }
            };
            let Some((base_path, base_stem, folder)) = merge_args else {
                show_toast(&u, &mut st.borrow_mut(), "Save this PDF first before merging", true);
                return;
            };
            w.send(WorkerJob::PickMergeDocuments { base_path, base_stem, current_folder: folder });
        });
    }
    {
        let ui_w = ui_weak.clone();
        ui.on_viewer_open_split_pdf(move || {
            if let Some(u) = ui_w.upgrade() {
                u.set_split_every_pages("1".into());
                u.set_split_modal_open(true);
            }
        });
    }
    {
        let st = state.clone();
        let w = worker.clone();
        ui.on_viewer_run_split(move |every| {
            let Some(doc_id) = st.borrow().active_doc.as_ref().map(|d| d.id) else { return };
            w.send(WorkerJob::PickSplitFolder { doc_id, every: every.max(1) as u32 });
        });
    }
    // ---- On-Canvas Text Selection & Markup ----
    {
        let st = state.clone();
        let eng = engine.clone();
        let ui_w = ui_weak.clone();
        ui.on_viewer_select_text_begin(move |sx, sy| {
            let Some(u) = ui_w.upgrade() else { return };
            let mut s = st.borrow_mut();
            let Some(doc_id) = s.active_doc.as_ref().map(|d| d.id) else { return };
            let vx = u.get_doc_content_x();
            let vy = u.get_doc_content_y();
            if let Some((page, px, py)) = screen_to_page_pt(&s, vx, vy, sx, sy) {
                if let Ok(Some(glyph)) = eng.nearest_glyph(doc_id, page, px, py) {
                    s.sel_page = Some(page);
                    s.sel_anchor_glyph = Some(glyph);
                    s.sel_end_glyph = Some(glyph);
                    s.sel_word_anchor = Some((page, px, py));
                    s.sel_word_focus = Some((page, px, py));
                    update_selection_rects(&u, &mut s, &eng);
                    return;
                }
            }
            clear_selection(&u, &mut s);
        });
    }
    {
        let st = state.clone();
        let eng = engine.clone();
        let ui_w = ui_weak.clone();
        ui.on_viewer_select_text_move(move |sx, sy| {
            let Some(u) = ui_w.upgrade() else { return };
            let mut s = st.borrow_mut();
            let (Some(doc_id), Some(sel_page)) = (s.active_doc.as_ref().map(|d| d.id), s.sel_page) else {
                return;
            };
            let vx = u.get_doc_content_x();
            let vy = u.get_doc_content_y();
            if let Some((page, px, py)) = screen_to_page_pt(&s, vx, vy, sx, sy) {
                if page == sel_page {
                    s.sel_word_focus = Some((page, px, py));
                    if let Ok(Some(glyph)) = eng.nearest_glyph(doc_id, page, px, py) {
                        if s.sel_end_glyph != Some(glyph) {
                            s.sel_end_glyph = Some(glyph);
                            update_selection_rects(&u, &mut s, &eng);
                        }
                    }
                }
            }
        });
    }
    {
        let st = state.clone();
        let ui_w = ui_weak.clone();
        ui.on_viewer_select_text_end(move || {
            let Some(u) = ui_w.upgrade() else { return };
            let mut s = st.borrow_mut();
            if s.sel_text.trim().is_empty() {
                clear_selection(&u, &mut s);
            }
        });
    }
    {
        let st = state.clone();
        let ui_w = ui_weak.clone();
        ui.on_viewer_clear_selection(move || {
            if let Some(u) = ui_w.upgrade() {
                clear_selection(&u, &mut st.borrow_mut());
            }
        });
    }
    {
        let st = state.clone();
        let ui_w = ui_weak.clone();
        ui.on_viewer_copy_selection(move || {
            let Some(u) = ui_w.upgrade() else { return };
            let mut s = st.borrow_mut();
            if s.sel_text.is_empty() {
                return;
            }
            let ok = copy_to_clipboard(&s.sel_text);
            show_toast(&u, &mut s, if ok { "Copied selected text" } else { "Clipboard unavailable" }, !ok);
        });
    }
    {
        let st = state.clone();
        let w = worker.clone();
        let ui_w = ui_weak.clone();
        ui.on_viewer_share_doc(move || {
            let Some(u) = ui_w.upgrade() else { return };
            let path = {
                let s = st.borrow();
                s.active_doc_path.clone().or_else(|| s.active_doc.as_ref().and_then(|d| d.path.clone())).unwrap_or_default()
            };
            if path.is_empty() {
                show_toast(&u, &mut st.borrow_mut(), "Save this document first to share", true);
                return;
            }
            w.send(WorkerJob::RevealFile { path });
        });
    }
    {
        let st = state.clone();
        let eng = engine.clone();
        let rf = trigger_refresh.clone();
        let w = worker.clone();
        let rc = req_counter.clone();
        let ui_w = ui_weak.clone();
        ui.on_viewer_markup_selection(move |kind| {
            let Some(u) = ui_w.upgrade() else { return };
            let target = {
                let s = st.borrow();
                let Some(d) = s.active_doc.as_ref() else {
                    drop(s);
                    show_toast(&u, &mut st.borrow_mut(), "Select text on the page first", true);
                    return;
                };
                let Some(page) = s.sel_page else {
                    drop(s);
                    show_toast(&u, &mut st.borrow_mut(), "Select text on the page first", true);
                    return;
                };
                if s.sel_rects.is_empty() {
                    drop(s);
                    show_toast(&u, &mut st.borrow_mut(), "Select text on the page first", true);
                    return;
                }
                (d.id, d.kind, page, page + 1, s.sel_rects.clone(), s.sel_word_anchor, s.sel_word_focus)
            };
            let hl_idx = u.get_highlight_color_idx();
            if target.1 == DocumentKind::Slides {
                let sel_text = st.borrow().sel_text.clone();
                let color_rgb = (kind.as_str() == "highlight").then(|| highlight_color_rgb(hl_idx));
                let res = {
                    let mut s = st.borrow_mut();
                    s.deck_session.as_mut().map(|ds| ds.markup_slide_selection(target.2 as usize, &target.4, &sel_text, kind.as_str(), color_rgb))
                };
                match res {
                    Some(Ok(_)) => {
                        let overlay_tint = markup_overlay_color(hl_idx, kind.as_str());
                        let mut s = st.borrow_mut();
                        for r in &target.4 {
                            let overlay_rect = match kind.as_str() {
                                "underline" => [r[0], r[3] - 1.5, r[2], r[3]],
                                "strikeout" => {
                                    let mid = (r[1] + r[3]) * 0.5;
                                    [r[0], mid - 0.75, r[2], mid + 0.75]
                                }
                                _ => *r,
                            };
                            s.pending_markups.push((target.0, target.2, overlay_rect, overlay_tint));
                        }
                        clear_selection(&u, &mut s);
                        sync_deck_state(&u, &mut s, &w, &rc, Some(target.2));
                        let label = match kind.as_str() {
                            "underline" => "Underline added",
                            "strikeout" => "Strikethrough added",
                            _ => "Highlight added",
                        };
                        show_toast(&u, &mut s, label, false);
                    }
                    Some(Err(e)) => show_toast(&u, &mut st.borrow_mut(), e, true),
                    None => show_toast(&u, &mut st.borrow_mut(), "Slide editing requires a .pptx file", true),
                }
                return;
            }
            let res = if target.1 == DocumentKind::Word {
                let (Some(anchor), Some(focus)) = (target.5, target.6) else {
                    show_toast(&u, &mut st.borrow_mut(), "Select text on the page first", true);
                    return;
                };
                eng.word_markup_selection(target.0, anchor, focus, kind.as_str(), word_highlight_color(hl_idx))
            } else {
                let color = match kind.as_str() {
                    "underline" => "#2563EB",
                    "strikeout" => "#DC2626",
                    _ => highlight_color_hex(hl_idx),
                };
                eng.add_markup_quads(target.0, target.3, kind.as_str(), &target.4, color)
            };
            match res {
                Ok(_) => {
                    let overlay_tint = markup_overlay_color(hl_idx, kind.as_str());
                    {
                        let mut s = st.borrow_mut();
                        for r in &target.4 {
                            let overlay_rect = match kind.as_str() {
                                "underline" => [r[0], r[3] - 1.5, r[2], r[3]],
                                "strikeout" => {
                                    let mid = (r[1] + r[3]) * 0.5;
                                    [r[0], mid - 0.75, r[2], mid + 0.75]
                                }
                                _ => *r,
                            };
                            s.pending_markups.push((target.0, target.2, overlay_rect, overlay_tint));
                        }
                        s.page_cache.invalidate_keep_stale(target.0, Some(target.2));
                        clear_selection(&u, &mut s);
                    }
                    rf();
                    let label = match kind.as_str() {
                        "underline" => "Underline added",
                        "strikeout" => "Strikethrough added",
                        _ => "Highlight added",
                    };
                    show_toast(&u, &mut st.borrow_mut(), label, false);
                }
                Err(e) => show_toast(&u, &mut st.borrow_mut(), e.to_string(), true),
            }
        });
    }
    // ---- Freehand Pencil Draw on PDF Canvas ----
    {
        let st = state.clone();
        let ui_w = ui_weak.clone();
        ui.on_viewer_ink_begin(move |sx, sy| {
            let Some(u) = ui_w.upgrade() else { return };
            let mut s = st.borrow_mut();
            let vx = u.get_doc_content_x();
            let vy = u.get_doc_content_y();
            if let Some((page, px, py)) = screen_to_page_pt(&s, vx, vy, sx, sy) {
                s.ink_page = Some(page);
                s.ink_stroke.clear();
                s.ink_stroke.push([px, py]);
                sync_visible_slices(&u, &mut s, true);
            }
        });
    }
    {
        let st = state.clone();
        let ui_w = ui_weak.clone();
        ui.on_viewer_ink_move(move |sx, sy| {
            let Some(u) = ui_w.upgrade() else { return };
            let mut s = st.borrow_mut();
            let Some(ink_page) = s.ink_page else { return };
            let vx = u.get_doc_content_x();
            let vy = u.get_doc_content_y();
            if let Some((page, px, py)) = screen_to_page_pt(&s, vx, vy, sx, sy) {
                if page == ink_page {
                    let far_enough = s.ink_stroke.last().map(|last| (px - last[0]).hypot(py - last[1]) >= 1.5).unwrap_or(true);
                    if far_enough {
                        s.ink_stroke.push([px, py]);
                        sync_visible_slices(&u, &mut s, true);
                    }
                }
            }
        });
    }
    {
        let st = state.clone();
        let eng = engine.clone();
        let rf = trigger_refresh.clone();
        let ui_w = ui_weak.clone();
        ui.on_viewer_ink_end(move || {
            let Some(u) = ui_w.upgrade() else { return };
            let commit = {
                let mut s = st.borrow_mut();
                let page = s.ink_page.take();
                let stroke = std::mem::take(&mut s.ink_stroke);
                let doc_id = s.active_doc.as_ref().map(|d| d.id);
                sync_visible_slices(&u, &mut s, true);
                match (doc_id, page) {
                    (Some(id), Some(p)) if stroke.len() >= 2 => Some((id, p + 1, stroke)),
                    _ => None,
                }
            };
            if let Some((doc_id, page_1, stroke)) = commit {
                let color = ink_color_hex(u.get_ink_color_idx());
                let width = ink_width_pt(u.get_ink_width_idx());
                match eng.add_ink_stroke(doc_id, page_1, vec![stroke], color, width) {
                    Ok(_) => rf(),
                    Err(e) => show_toast(&u, &mut st.borrow_mut(), e.to_string(), true),
                }
            }
        });
    }
    // ---- Insert / Edit / Delete Added PDF Text ----
    {
        let st = state.clone();
        let ui_w = ui_weak.clone();
        ui.on_viewer_pdf_text_pick_point(move |sx, sy| {
            let Some(u) = ui_w.upgrade() else { return };
            let mut s = st.borrow_mut();
            let vx = u.get_doc_content_x();
            let vy = u.get_doc_content_y();
            if let Some((page, px, py)) = screen_to_page_pt(&s, vx, vy, sx, sy) {
                s.pdf_text_pos = Some((page, px, py));
                u.set_pdf_text_place_label(format!("p.{} · {:.0},{:.0}", page + 1, px, py).into());
            }
        });
    }
    {
        let st = state.clone();
        let eng = engine.clone();
        let ui_w = ui_weak.clone();
        ui.on_viewer_pdf_text_refresh(move || {
            let Some(u) = ui_w.upgrade() else { return };
            let mut s = st.borrow_mut();
            if s.pdf_text_pos.is_none() {
                let p = s.current_page;
                s.pdf_text_pos = Some((p, 72.0, 96.0));
                u.set_pdf_text_place_label(format!("p.{} · 72,96", p + 1).into());
            }
            sync_added_text_items(&u, &mut s, &eng);
        });
    }
    {
        let st = state.clone();
        let eng = engine.clone();
        let rf = trigger_refresh.clone();
        let ui_w = ui_weak.clone();
        ui.on_viewer_pdf_text_apply(move || {
            let Some(u) = ui_w.upgrade() else { return };
            let text = u.get_pdf_text_input().trim().to_string();
            if text.is_empty() {
                show_toast(&u, &mut st.borrow_mut(), "Enter some text first", true);
                return;
            }
            let size = u.get_pdf_text_size().clamp(6, 144) as f32;
            let bold = u.get_pdf_text_bold();
            let italic = u.get_pdf_text_italic();
            let color = pdf_text_color_hex(u.get_pdf_text_color_idx());
            let edit_idx = u.get_pdf_text_edit_index();
            let (doc_id, page_0, x, y) = {
                let s = st.borrow();
                let Some(d) = s.active_doc.as_ref() else { return };
                let (p, px, py) = s.pdf_text_pos.unwrap_or((s.current_page, 72.0, 96.0));
                (d.id, p, px, py)
            };
            let res = if edit_idx > 0 {
                eng.update_page_text(doc_id, page_0 + 1, edit_idx as u32, &text, size, bold, italic, color)
            } else {
                eng.add_page_text(doc_id, page_0 + 1, &text, [x, y], 240.0, size, bold, italic, color)
            };
            match res {
                Ok(_) => {
                    u.set_pdf_text_input("".into());
                    u.set_pdf_text_edit_index(-1);
                    let mut s = st.borrow_mut();
                    sync_added_text_items(&u, &mut s, &eng);
                    show_toast(&u, &mut s, if edit_idx > 0 { "Text updated" } else { "Text added" }, false);
                    drop(s);
                    rf();
                }
                Err(e) => show_toast(&u, &mut st.borrow_mut(), e.to_string(), true),
            }
        });
    }
    {
        let st = state.clone();
        let ui_w = ui_weak.clone();
        ui.on_viewer_pdf_text_edit_item(move |page, index| {
            let Some(u) = ui_w.upgrade() else { return };
            let found = st
                .borrow()
                .added_texts
                .iter()
                .find(|it| it.page == page as u32 && it.index == index as u32)
                .map(|it| (it.text.clone(), it.size.round() as i32, it.bold, it.italic, it.rect));
            if let Some((text, size, bold, italic, rect)) = found {
                u.set_pdf_text_input(text.into());
                u.set_pdf_text_size(size.clamp(6, 144));
                u.set_pdf_text_bold(bold);
                u.set_pdf_text_italic(italic);
                u.set_pdf_text_edit_index(index);
                u.set_pdf_text_place_label(format!("p.{} · {:.0},{:.0}", page + 1, rect[0], rect[1]).into());
                st.borrow_mut().pdf_text_pos = Some((page as u32, rect[0], rect[1]));
            }
        });
    }
    {
        let st = state.clone();
        let eng = engine.clone();
        let rf = trigger_refresh.clone();
        let ui_w = ui_weak.clone();
        ui.on_viewer_pdf_text_delete_item(move |page, index| {
            let Some(u) = ui_w.upgrade() else { return };
            let Some(doc_id) = st.borrow().active_doc.as_ref().map(|d| d.id) else { return };
            match eng.delete_page_content(doc_id, page as u32 + 1, index as u32) {
                Ok(_) => {
                    if u.get_pdf_text_edit_index() == index {
                        u.set_pdf_text_edit_index(-1);
                        u.set_pdf_text_input("".into());
                    }
                    let mut s = st.borrow_mut();
                    sync_added_text_items(&u, &mut s, &eng);
                    show_toast(&u, &mut s, "Text deleted", false);
                    drop(s);
                    rf();
                }
                Err(e) => show_toast(&u, &mut st.borrow_mut(), e.to_string(), true),
            }
        });
    }
    {
        let ui_w = ui_weak.clone();
        ui.on_viewer_pdf_text_cancel_edit(move || {
            if let Some(u) = ui_w.upgrade() {
                u.set_pdf_text_edit_index(-1);
                u.set_pdf_text_input("".into());
            }
        });
    }
    {
        let st = state.clone();
        let ui_w = ui_weak.clone();
        ui.on_viewer_comment_selection(move || {
            let Some(u) = ui_w.upgrade() else { return };
            let txt = st.borrow().sel_text.clone();
            if !txt.trim().is_empty() {
                u.set_new_comment_text(format!("\"{}\" — ", txt.trim()).into());
            }
            u.set_viewer_comments_open(true);
            u.set_viewer_search_open(false);
        });
    }
    // ---- Signatures (Draw / Type / Image) ----
    {
        let st = state.clone();
        let ui_w = ui_weak.clone();
        ui.on_viewer_open_signature_modal(move || {
            if let Some(u) = ui_w.upgrade() {
                st.borrow_mut().sig_strokes.clear();
                u.set_sig_path_preview("".into());
                u.set_sig_mode(0);
                u.set_signature_modal_open(true);
            }
        });
    }
    {
        let st = state.clone();
        let ui_w = ui_weak.clone();
        ui.on_sig_draw_begin(move |nx, ny| {
            let mut s = st.borrow_mut();
            s.sig_strokes.push(vec![[nx.clamp(0.0, 1.0), ny.clamp(0.0, 1.0)]]);
            if let Some(u) = ui_w.upgrade() {
                u.set_sig_path_preview(sig_strokes_to_svg(&s.sig_strokes).into());
            }
        });
    }
    {
        let st = state.clone();
        let ui_w = ui_weak.clone();
        ui.on_sig_draw_move(move |nx, ny| {
            let mut s = st.borrow_mut();
            if let Some(last) = s.sig_strokes.last_mut() {
                last.push([nx.clamp(0.0, 1.0), ny.clamp(0.0, 1.0)]);
                if let Some(u) = ui_w.upgrade() {
                    u.set_sig_path_preview(sig_strokes_to_svg(&s.sig_strokes).into());
                }
            }
        });
    }
    ui.on_sig_draw_end(|| {});
    {
        let st = state.clone();
        let ui_w = ui_weak.clone();
        ui.on_sig_clear(move || {
            st.borrow_mut().sig_strokes.clear();
            if let Some(u) = ui_w.upgrade() {
                u.set_sig_path_preview("".into());
            }
        });
    }
    {
        let st = state.clone();
        let eng = engine.clone();
        let rf = trigger_refresh.clone();
        let ui_w = ui_weak.clone();
        ui.on_sig_apply_drawn(move || {
            let Some(u) = ui_w.upgrade() else { return };
            let placement = u.get_sig_placement();
            let (doc_id, page_1based, strokes) = {
                let s = st.borrow();
                let Some(d) = s.active_doc.as_ref() else { return };
                let (pw, ph) = s.doc_pages.get(s.current_page as usize).map(|p| (p.width, p.height)).unwrap_or((612.0, 792.0));
                let [x0, y0, x1, y1] = sig_placement_rect(pw, ph, placement);
                let mapped: Vec<Vec<[f32; 2]>> = s
                    .sig_strokes
                    .iter()
                    .filter(|st_pts| st_pts.len() >= 2)
                    .map(|st_pts| st_pts.iter().map(|&[nx, ny]| [x0 + nx * (x1 - x0), y0 + ny * (y1 - y0)]).collect())
                    .collect();
                if mapped.is_empty() {
                    return;
                }
                (d.id, s.current_page + 1, mapped)
            };
            match eng.add_ink_signature(doc_id, page_1based, strokes, "#172033") {
                Ok(_) => {
                    u.set_signature_modal_open(false);
                    st.borrow_mut().sig_strokes.clear();
                    u.set_sig_path_preview("".into());
                    rf();
                    show_toast(&u, &mut st.borrow_mut(), "Signature placed", false);
                }
                Err(e) => show_toast(&u, &mut st.borrow_mut(), e.to_string(), true),
            }
        });
    }
    {
        let st = state.clone();
        let eng = engine.clone();
        let rf = trigger_refresh.clone();
        let ui_w = ui_weak.clone();
        ui.on_sig_apply_typed(move |name| {
            let Some(u) = ui_w.upgrade() else { return };
            let trimmed = name.trim();
            if trimmed.is_empty() {
                return;
            }
            let placement = u.get_sig_placement();
            let (doc_id, page_1based, rect) = {
                let s = st.borrow();
                let Some(d) = s.active_doc.as_ref() else { return };
                let (pw, ph) = s.doc_pages.get(s.current_page as usize).map(|p| (p.width, p.height)).unwrap_or((612.0, 792.0));
                (d.id, s.current_page + 1, sig_placement_rect(pw, ph, placement))
            };
            match eng.add_text_signature(doc_id, page_1based, trimmed, rect, 22.0) {
                Ok(_) => {
                    u.set_signature_modal_open(false);
                    rf();
                    show_toast(&u, &mut st.borrow_mut(), "Signature placed", false);
                }
                Err(e) => show_toast(&u, &mut st.borrow_mut(), e.to_string(), true),
            }
        });
    }
    {
        let st = state.clone();
        let w = worker.clone();
        let ui_w = ui_weak.clone();
        ui.on_sig_pick_image(move || {
            let Some(u) = ui_w.upgrade() else { return };
            let placement = u.get_sig_placement();
            let (doc_id, page_1based, rect) = {
                let s = st.borrow();
                let Some(d) = s.active_doc.as_ref() else { return };
                let (pw, ph) = s.doc_pages.get(s.current_page as usize).map(|p| (p.width, p.height)).unwrap_or((612.0, 792.0));
                (d.id, s.current_page + 1, sig_placement_rect(pw, ph, placement))
            };
            w.send(WorkerJob::PickSignatureImage { doc_id, page_1based, rect });
        });
    }
    // ---- Interactive PDF Form Filling ----
    {
        let st = state.clone();
        let eng = engine.clone();
        let ui_w = ui_weak.clone();
        ui.on_viewer_open_forms_modal(move || {
            let Some(u) = ui_w.upgrade() else { return };
            sync_form_fields(&u, &mut st.borrow_mut(), &eng);
            u.set_forms_modal_open(true);
        });
    }
    {
        let st = state.clone();
        ui.on_form_field_set_text(move |idx, text| {
            let mut s = st.borrow_mut();
            if let Some(entry) = s.form_widgets.get_mut(idx.max(0) as usize) {
                entry.3 = text.to_string();
            }
        });
    }
    {
        let st = state.clone();
        let ui_w = ui_weak.clone();
        ui.on_form_field_toggle(move |idx| {
            let Some(u) = ui_w.upgrade() else { return };
            let mut s = st.borrow_mut();
            let i = idx.max(0) as usize;
            if let Some(entry) = s.form_widgets.get_mut(i) {
                entry.4 = !entry.4;
                let rows: Vec<FormFieldRow> = s
                    .form_widgets
                    .iter()
                    .map(|(name, kind, page, val, checked, ro)| FormFieldRow {
                        name: name.clone().into(),
                        kind: kind.clone().into(),
                        page: *page as i32,
                        value: val.clone().into(),
                        checked: *checked,
                        read_only: *ro,
                    })
                    .collect();
                u.set_form_fields(ModelRc::new(VecModel::from(rows)));
            }
        });
    }
    {
        let st = state.clone();
        let eng = engine.clone();
        let rf = trigger_refresh.clone();
        let ui_w = ui_weak.clone();
        ui.on_form_apply_all(move || {
            let Some(u) = ui_w.upgrade() else { return };
            let (doc_id, values) = {
                let s = st.borrow();
                let Some(d) = s.active_doc.as_ref() else { return };
                let mut map = serde_json::Map::new();
                for (name, kind, _, val, checked, ro) in &s.form_widgets {
                    if *ro || kind == "signature" || kind == "button" {
                        continue;
                    }
                    if kind == "checkbox" {
                        map.insert(name.clone(), serde_json::Value::Bool(*checked));
                    } else {
                        map.insert(name.clone(), serde_json::Value::String(val.clone()));
                    }
                }
                (d.id, serde_json::Value::Object(map))
            };
            match eng.fill_form(doc_id, values) {
                Ok(_) => {
                    u.set_forms_modal_open(false);
                    rf();
                    show_toast(&u, &mut st.borrow_mut(), "Form fields updated", false);
                }
                Err(e) => show_toast(&u, &mut st.borrow_mut(), e.to_string(), true),
            }
        });
    }
    {
        let st = state.clone();
        let eng = engine.clone();
        let rf = trigger_refresh.clone();
        let w = worker.clone();
        let rc = req_counter.clone();
        let ui_w = ui_weak.clone();
        ui.on_viewer_undo(move || {
            let Some((id, kind)) = st.borrow().active_doc.as_ref().map(|d| (d.id, d.kind)) else {
                return;
            };
            if kind == DocumentKind::Slides {
                if let Some(u) = ui_w.upgrade() {
                    let mut s = st.borrow_mut();
                    let changed = s.deck_session.as_mut().map(|ds| ds.undo()).unwrap_or(false);
                    if changed {
                        sync_deck_state(&u, &mut s, &w, &rc, None);
                    }
                }
                return;
            }
            if kind == DocumentKind::Sheets {
                if let Some(u) = ui_w.upgrade() {
                    let mut s = st.borrow_mut();
                    sheet_commit_if_editing(&u, &mut s, &eng);
                    if eng.undo(id, kind).is_ok() {
                        sheet_reload_metadata_and_view(&u, &mut s, &eng, true);
                    }
                }
                return;
            }
            if eng.undo(id, kind).is_ok() {
                st.borrow_mut().page_cache.invalidate_keep_stale(id, None);
                rf();
            }
        });
    }
    {
        let st = state.clone();
        let eng = engine.clone();
        let rf = trigger_refresh.clone();
        let w = worker.clone();
        let rc = req_counter.clone();
        let ui_w = ui_weak.clone();
        ui.on_viewer_redo(move || {
            let Some((id, kind)) = st.borrow().active_doc.as_ref().map(|d| (d.id, d.kind)) else {
                return;
            };
            if kind == DocumentKind::Slides {
                if let Some(u) = ui_w.upgrade() {
                    let mut s = st.borrow_mut();
                    let changed = s.deck_session.as_mut().map(|ds| ds.redo()).unwrap_or(false);
                    if changed {
                        sync_deck_state(&u, &mut s, &w, &rc, None);
                    }
                }
                return;
            }
            if kind == DocumentKind::Sheets {
                if let Some(u) = ui_w.upgrade() {
                    let mut s = st.borrow_mut();
                    sheet_commit_if_editing(&u, &mut s, &eng);
                    if eng.redo(id, kind).is_ok() {
                        sheet_reload_metadata_and_view(&u, &mut s, &eng, true);
                    }
                }
                return;
            }
            if eng.redo(id, kind).is_ok() {
                st.borrow_mut().page_cache.invalidate_keep_stale(id, None);
                rf();
            }
        });
    }

    // ---- Save & Export (Save = direct in-place save; Save As = native dialog) ----
    {
        let st = state.clone();
        let w = worker.clone();
        ui.on_viewer_save(move || {
            let s = st.borrow();
            let Some(d) = s.active_doc.as_ref() else { return };
            let path = s.active_doc_path.clone().unwrap_or_default();
            // Save directly in-place for PDF/Word/Sheets/Slides when path exists; open dialog otherwise
            if path.is_empty() {
                let ext = std::path::Path::new(&d.name)
                    .extension()
                    .and_then(|e| e.to_str())
                    .map(|e| e.to_string())
                    .or_else(|| (d.kind == DocumentKind::Slides).then(|| "pptx".to_string()));
                w.send(WorkerJob::PickSaveDocument {
                    title: if d.kind == DocumentKind::Slides { "Save Presentation".into() } else { "Save Document".into() },
                    suggested_name: d.name.clone(),
                    preferred_folder: doc_preferred_folder(&s),
                    extension: ext,
                    doc_id: d.id,
                    kind: d.kind,
                    export_format: (d.kind == DocumentKind::Slides).then(|| "pptx".to_string()),
                });
            } else {
                w.send(WorkerJob::RunSave { doc_id: d.id, kind: d.kind, path, save_as: false });
            }
        });
    }
    {
        let st = state.clone();
        let w = worker.clone();
        ui.on_viewer_save_as(move || {
            let s = st.borrow();
            let Some(d) = s.active_doc.as_ref() else { return };
            let ext = std::path::Path::new(&d.name).extension().and_then(|e| e.to_str()).map(|e| e.to_string());
            w.send(WorkerJob::PickSaveDocument {
                title: "Save Copy As".into(),
                suggested_name: d.name.clone(),
                preferred_folder: doc_preferred_folder(&s),
                extension: ext,
                doc_id: d.id,
                kind: d.kind,
                export_format: None,
            });
        });
    }
    {
        let st = state.clone();
        let w = worker.clone();
        ui.on_viewer_export_highlights(move || {
            let s = st.borrow();
            let Some(d) = s.active_doc.as_ref() else { return };
            let stem = doc_stem(&d.name);
            w.send(WorkerJob::PickSaveDocument {
                title: "Export Highlights as Markdown".into(),
                suggested_name: format!("{stem}_highlights.md"),
                preferred_folder: doc_preferred_folder(&s),
                extension: Some("md".into()),
                doc_id: d.id,
                kind: d.kind,
                export_format: Some("md".into()),
            });
        });
    }
    {
        let st = state.clone();
        let w = worker.clone();
        ui.on_viewer_export_text(move || {
            let s = st.borrow();
            let Some(d) = s.active_doc.as_ref() else { return };
            let stem = doc_stem(&d.name);
            w.send(WorkerJob::PickSaveDocument {
                title: "Export Extracted Text".into(),
                suggested_name: format!("{stem}.txt"),
                preferred_folder: doc_preferred_folder(&s),
                extension: Some("txt".into()),
                doc_id: d.id,
                kind: d.kind,
                export_format: Some("txt".into()),
            });
        });
    }
    {
        let st = state.clone();
        let w = worker.clone();
        ui.on_viewer_export_pdf(move || {
            let s = st.borrow();
            let Some(d) = s.active_doc.as_ref() else { return };
            let stem = doc_stem(&d.name);
            w.send(WorkerJob::PickSaveDocument {
                title: "Export as PDF".into(),
                suggested_name: format!("{stem}.pdf"),
                preferred_folder: doc_preferred_folder(&s),
                extension: Some("pdf".into()),
                doc_id: d.id,
                kind: d.kind,
                export_format: Some("pdf".into()),
            });
        });
    }
    {
        let st = state.clone();
        let eng = engine.clone();
        let ui_w = ui_weak.clone();
        ui.on_viewer_copy_text(move || {
            let mut s = st.borrow_mut();
            let text = if let Some(doc) = s.active_doc.as_ref() {
                let doc_id = doc.id;
                let page = s.current_page;
                let is_deck = doc.kind == DocumentKind::Slides && s.deck_session.is_some();
                if let Some(cached) = s.page_cache.page_text(doc_id, page) {
                    cached.to_string()
                } else {
                    let extracted = if is_deck {
                        s.deck_session
                            .as_ref()
                            .map(|ds| {
                                let pres = ds.pres();
                                pres.slides
                                    .get(page as usize)
                                    .map(|sl| {
                                        sl.shapes
                                            .iter()
                                            .filter_map(|sh| sh.text.as_ref())
                                            .map(|tb| tb.text())
                                            .collect::<Vec<_>>()
                                            .join("\n")
                                    })
                                    .unwrap_or_default()
                            })
                            .unwrap_or_default()
                    } else {
                        eng.page_text(doc_id, page).unwrap_or_default()
                    };
                    s.page_cache.set_page_text(doc_id, page, extracted.clone());
                    s.last_page_text = extracted.clone();
                    if let Some(u) = ui_w.upgrade() {
                        u.set_page_text(extracted.clone().into());
                    }
                    extracted
                }
            } else {
                s.last_page_text.clone()
            };
            let ok = copy_to_clipboard(&text);
            if let Some(u) = ui_w.upgrade() {
                show_toast(&u, &mut s, if ok { "Copied page text" } else { "Clipboard unavailable" }, !ok);
            }
        });
    }
    {
        let st = state.clone();
        let ui_w = ui_weak.clone();
        ui.on_viewer_copy_any(move |text| {
            let mut s = st.borrow_mut();
            let ok = copy_to_clipboard(text.as_str());
            if let Some(u) = ui_w.upgrade() {
                show_toast(&u, &mut s, if ok { "Copied to clipboard" } else { "Clipboard unavailable" }, !ok);
            }
        });
    }

    // ---- Search, Comments & Highlights ----
    {
        let st = state.clone();
        let eng = engine.clone();
        let w = worker.clone();
        let ui_w = ui_weak.clone();
        ui.on_viewer_search(move |q| {
            let mut s = st.borrow_mut();
            let Some(d) = s.active_doc.clone() else { return };
            s.search_query = q.to_string();
            if d.kind == DocumentKind::Sheets {
                if q.trim().is_empty() {
                    s.sheet_view.find_query.clear();
                    s.sheet_view.find_hits.clear();
                    s.sheet_view.find_hit_set.clear();
                    s.sheet_view.find_active_idx = -1;
                    if let Some(u) = ui_w.upgrade() {
                        sheet_sync_viewport(&u, &mut s, &eng, false);
                    }
                    return;
                }
                w.send(WorkerJob::Search {
                    doc_id: d.id,
                    kind: d.kind,
                    sheet: s.active_sheet,
                    page_count: d.pages.len() as u32,
                    query: q.to_string(),
                    case_sensitive: false,
                });
                return;
            }
            if q.trim().is_empty() {
                s.search_hits.clear();
                s.active_hit_idx = -1;
                if let Some(idx) = s.active_doc_idx {
                    if let Some(tab) = s.open_docs.get_mut(idx) {
                        tab.search_query.clear();
                        tab.search_hits.clear();
                        tab.active_hit_idx = -1;
                    }
                }
                if let Some(u) = ui_w.upgrade() {
                    u.set_search_hits(ModelRc::new(VecModel::from(Vec::<SearchHitRow>::new())));
                    u.set_active_hit_idx(-1);
                    sync_visible_slices(&u, &mut s, true);
                }
                return;
            }
            w.send(WorkerJob::Search {
                doc_id: d.id,
                kind: d.kind,
                sheet: 0,
                page_count: d.pages.len() as u32,
                query: q.to_string(),
                case_sensitive: false,
            });
        });
    }
    {
        let st = state.clone();
        let go = smooth_goto_page.clone();
        let ui_w = ui_weak.clone();
        ui.on_viewer_select_search_hit(move |idx| {
            let Some(u) = ui_w.upgrade() else { return };
            let target_page = {
                let mut s = st.borrow_mut();
                if idx < 0 || idx as usize >= s.search_hits.len() {
                    return;
                }
                s.active_hit_idx = idx;
                if let Some(ti) = s.active_doc_idx {
                    if let Some(tab) = s.open_docs.get_mut(ti) {
                        tab.active_hit_idx = idx;
                    }
                }
                let p = s.search_hits[idx as usize].range.page;
                u.set_active_hit_idx(idx);
                sync_visible_slices(&u, &mut s, true);
                p
            };
            go(target_page);
        });
    }
    {
        let st = state.clone();
        let eng = engine.clone();
        let go = smooth_goto_page.clone();
        let ui_w = ui_weak.clone();
        ui.on_viewer_prev_search_hit(move || {
            let Some(u) = ui_w.upgrade() else { return };
            let target_page = {
                let mut s = st.borrow_mut();
                if s.active_doc.as_ref().map(|d| d.kind) == Some(DocumentKind::Sheets) {
                    let len = s.sheet_view.find_hits.len() as i32;
                    if len == 0 {
                        return;
                    }
                    let next = if s.sheet_view.find_active_idx <= 0 { len - 1 } else { s.sheet_view.find_active_idx - 1 };
                    s.sheet_view.find_active_idx = next;
                    let h = s.sheet_view.find_hits[next as usize];
                    s.sheet_view.sel_row = h.row0;
                    s.sheet_view.sel_col = h.col0;
                    s.sheet_view.sel_anchor_row = h.row0;
                    s.sheet_view.sel_anchor_col = h.col0;
                    s.sheet_view.sel_end_row = h.row0;
                    s.sheet_view.sel_end_col = h.col0;
                    s.sheet_view.ensure_cell_visible(h.row0, h.col0, true);
                    sheet_sync_viewport(&u, &mut s, &eng, true);
                    sheet_sync_formula_and_format(&u, &mut s, &eng, true);
                    sheet_update_selection_stats(&u, &mut s, &eng);
                    return;
                }
                let len = s.search_hits.len() as i32;
                if len == 0 {
                    return;
                }
                let next = if s.active_hit_idx <= 0 { len - 1 } else { s.active_hit_idx - 1 };
                s.active_hit_idx = next;
                if let Some(ti) = s.active_doc_idx {
                    if let Some(tab) = s.open_docs.get_mut(ti) {
                        tab.active_hit_idx = next;
                    }
                }
                let p = s.search_hits[next as usize].range.page;
                u.set_active_hit_idx(next);
                sync_visible_slices(&u, &mut s, true);
                p
            };
            go(target_page);
        });
    }
    {
        let st = state.clone();
        let eng = engine.clone();
        let w = worker.clone();
        let go = smooth_goto_page.clone();
        let ui_w = ui_weak.clone();
        ui.on_viewer_next_search_hit(move || {
            let Some(u) = ui_w.upgrade() else { return };
            let target_page = {
                let mut s = st.borrow_mut();
                if s.active_doc.as_ref().map(|d| d.kind) == Some(DocumentKind::Sheets) {
                    let typed = u.get_search_query().to_string();
                    if typed.trim() != s.sheet_view.find_query.trim() {
                        if let Some(d) = s.active_doc.as_ref() {
                            w.send(WorkerJob::Search {
                                doc_id: d.id,
                                kind: d.kind,
                                sheet: s.active_sheet,
                                page_count: d.pages.len() as u32,
                                query: typed,
                                case_sensitive: false,
                            });
                        }
                        return;
                    }
                    let len = s.sheet_view.find_hits.len() as i32;
                    if len == 0 {
                        return;
                    }
                    let next = if s.sheet_view.find_active_idx < 0 || s.sheet_view.find_active_idx + 1 >= len {
                        0
                    } else {
                        s.sheet_view.find_active_idx + 1
                    };
                    s.sheet_view.find_active_idx = next;
                    let h = s.sheet_view.find_hits[next as usize];
                    s.sheet_view.sel_row = h.row0;
                    s.sheet_view.sel_col = h.col0;
                    s.sheet_view.sel_anchor_row = h.row0;
                    s.sheet_view.sel_anchor_col = h.col0;
                    s.sheet_view.sel_end_row = h.row0;
                    s.sheet_view.sel_end_col = h.col0;
                    s.sheet_view.ensure_cell_visible(h.row0, h.col0, true);
                    sheet_sync_viewport(&u, &mut s, &eng, true);
                    sheet_sync_formula_and_format(&u, &mut s, &eng, true);
                    sheet_update_selection_stats(&u, &mut s, &eng);
                    return;
                }
                let len = s.search_hits.len() as i32;
                if len == 0 {
                    return;
                }
                let next = if s.active_hit_idx < 0 || s.active_hit_idx + 1 >= len { 0 } else { s.active_hit_idx + 1 };
                s.active_hit_idx = next;
                if let Some(ti) = s.active_doc_idx {
                    if let Some(tab) = s.open_docs.get_mut(ti) {
                        tab.active_hit_idx = next;
                    }
                }
                let p = s.search_hits[next as usize].range.page;
                u.set_active_hit_idx(next);
                sync_visible_slices(&u, &mut s, true);
                p
            };
            go(target_page);
        });
    }
    {
        let st = state.clone();
        let eng = engine.clone();
        let rf = trigger_refresh.clone();
        let w = worker.clone();
        let rc = req_counter.clone();
        let ui_w = ui_weak.clone();
        ui.on_viewer_highlight_active_hit(move || {
            let Some(u) = ui_w.upgrade() else { return };
            let target = {
                let s = st.borrow();
                let Some(d) = s.active_doc.as_ref() else { return };
                let idx = s.active_hit_idx;
                if idx < 0 || idx as usize >= s.search_hits.len() {
                    return;
                }
                let h = &s.search_hits[idx as usize];
                let r = &h.rects;
                if r.len() < 4 {
                    return;
                }
                (d.id, d.kind, h.range.page + 1, [r[0], r[1], r[2], r[3]])
            };
            let hl_idx = u.get_highlight_color_idx();
            if target.1 == DocumentKind::Slides {
                let color_rgb = Some(highlight_color_rgb(hl_idx));
                let slide_idx = (target.2 - 1) as usize;
                let res = {
                    let mut s = st.borrow_mut();
                    s.deck_session.as_mut().map(|ds| ds.markup_slide_selection(slide_idx, &[target.3], "", "highlight", color_rgb))
                };
                match res {
                    Some(Ok(_)) => {
                        let tint = markup_overlay_color(hl_idx, "highlight");
                        let mut s = st.borrow_mut();
                        s.pending_markups.push((target.0, target.2 - 1, target.3, tint));
                        sync_deck_state(&u, &mut s, &w, &rc, Some(target.2 - 1));
                        show_toast(&u, &mut s, "Highlight added", false);
                    }
                    Some(Err(e)) => show_toast(&u, &mut st.borrow_mut(), e, true),
                    None => show_toast(&u, &mut st.borrow_mut(), "Slide editing requires a .pptx file", true),
                }
                return;
            }
            let res = if target.1 == DocumentKind::Word {
                let r = target.3;
                let cy = (r[1] + r[3]) * 0.5;
                eng.word_markup_selection(target.0, (target.2 - 1, r[0], cy), (target.2 - 1, r[2], cy), "highlight", word_highlight_color(hl_idx))
            } else {
                let color = highlight_color_hex(hl_idx);
                eng.add_highlight_on_search(target.0, target.2, target.3, color)
            };
            match res {
                Ok(_) => {
                    let tint = markup_overlay_color(hl_idx, "highlight");
                    {
                        let mut s = st.borrow_mut();
                        s.pending_markups.push((target.0, target.2 - 1, target.3, tint));
                        s.page_cache.invalidate_keep_stale(target.0, Some(target.2 - 1));
                        sync_visible_slices(&u, &mut s, true);
                    }
                    rf();
                    show_toast(&u, &mut st.borrow_mut(), "Highlight added", false);
                }
                Err(e) => {
                    show_toast(&u, &mut st.borrow_mut(), e.to_string(), true);
                }
            }
        });
    }
    {
        let st = state.clone();
        let eng = engine.clone();
        let rf = trigger_refresh.clone();
        let ui_w = ui_weak.clone();
        ui.on_viewer_highlight_text_on_page(move |phrase| {
            let Some(u) = ui_w.upgrade() else { return };
            let needle = phrase.trim();
            if needle.is_empty() {
                return;
            }
            let (doc_id, page) = {
                let s = st.borrow();
                let Some(d) = s.active_doc.as_ref() else { return };
                (d.id, s.current_page + 1)
            };
            let color = highlight_color_hex(u.get_highlight_color_idx());
            match eng.add_highlight_find(doc_id, page, needle, true, color) {
                Ok(_) => {
                    rf();
                    show_toast(&u, &mut st.borrow_mut(), "Highlighted text", false);
                }
                Err(e) => {
                    show_toast(&u, &mut st.borrow_mut(), e.to_string(), true);
                }
            }
        });
    }
    {
        let st = state.clone();
        let eng = engine.clone();
        let rf = trigger_refresh.clone();
        let ui_w = ui_weak.clone();
        ui.on_viewer_highlight_hit(move |page, x0, y0, x1, y1| {
            let doc_id = {
                let s = st.borrow();
                let Some(d) = s.active_doc.as_ref() else { return };
                d.id
            };
            let color = ui_w.upgrade().map(|u| highlight_color_hex(u.get_highlight_color_idx())).unwrap_or(HIGHLIGHT_HEX[0]);
            match eng.add_highlight_on_search(doc_id, page as u32 + 1, [x0, y0, x1, y1], color) {
                Ok(_) => {
                    rf();
                    if let Some(u) = ui_w.upgrade() {
                        show_toast(&u, &mut st.borrow_mut(), "Highlight added", false);
                    }
                }
                Err(e) => {
                    if let Some(u) = ui_w.upgrade() {
                        show_toast(&u, &mut st.borrow_mut(), e.to_string(), true);
                    }
                }
            }
        });
    }
    {
        let st = state.clone();
        let eng = engine.clone();
        let rf = trigger_refresh.clone();
        let ui_w = ui_weak.clone();
        ui.on_viewer_add_comment(move |text| {
            let (doc_id, page, author) = {
                let s = st.borrow();
                let Some(d) = s.active_doc.as_ref() else { return };
                (d.id, s.current_page + 1, s.settings.author_name.clone())
            };
            match eng.add_comment(doc_id, page, text.as_str(), &author, "orange", 48.0, 48.0) {
                Ok(_) => {
                    rf();
                    if let Some(u) = ui_w.upgrade() {
                        show_toast(&u, &mut st.borrow_mut(), "Comment added", false);
                    }
                }
                Err(e) => {
                    if let Some(u) = ui_w.upgrade() {
                        show_toast(&u, &mut st.borrow_mut(), e.to_string(), true);
                    }
                }
            }
        });
    }
    {
        let st = state.clone();
        let eng = engine.clone();
        let rf = trigger_refresh.clone();
        ui.on_viewer_delete_comment(move |page, index| {
            let Some(doc_id) = st.borrow().active_doc.as_ref().map(|d| d.id) else {
                return;
            };
            if eng.delete_comment(doc_id, page as u32 + 1, index as u32).is_ok() {
                rf();
            }
        });
    }

    // ---- Word Editing ----
    // ---- Excel / ODS / CSV Virtualized Spreadsheet Grid ----
    {
        let st = state.clone();
        let eng = engine.clone();
        let w = worker.clone();
        let ui_w = ui_weak.clone();
        ui.on_viewer_select_sheet(move |idx| {
            let Some(u) = ui_w.upgrade() else { return };
            let mut s = st.borrow_mut();
            sheet_commit_if_editing(&u, &mut s, &eng);
            let Some(doc_id) = s.active_doc.as_ref().map(|d| d.id) else {
                return;
            };
            s.active_sheet = idx.max(0) as u32;
            s.selected_row = 0;
            s.selected_col = 0;
            s.sheet_view.sel_row = 0;
            s.sheet_view.sel_col = 0;
            s.sheet_view.sel_anchor_row = 0;
            s.sheet_view.sel_anchor_col = 0;
            s.sheet_view.sel_end_row = 0;
            s.sheet_view.sel_end_col = 0;
            s.sheet_view.scroll_x = 0.0;
            s.sheet_view.scroll_y = 0.0;
            s.sheet_view.find_query.clear();
            s.sheet_view.find_hits.clear();
            s.sheet_view.find_hit_set.clear();
            s.sheet_view.find_active_idx = -1;
            u.set_search_query("".into());
            s.sheet_view.last_window = None;
            let vw = s.sheet_view.viewport_w.max(120.0);
            let vh = s.sheet_view.viewport_h.max(80.0);
            let vis_r = ((vh / SHEET_ROW_H).ceil() as u32 + 4).min(80);
            let vis_c = ((vw / SHEET_DEFAULT_COL_W).ceil() as u32 + 4).min(48);
            w.send(WorkerJob::LoadSheet { doc_id, sheet: s.active_sheet, row0: 0, rows: vis_r, col0: 0, cols: vis_c });
        });
    }
    {
        let st = state.clone();
        let eng = engine.clone();
        let ui_w = ui_weak.clone();
        ui.on_sheet_viewport_resized(move |vw, vh| {
            if vw <= 10.0 || vh <= 10.0 {
                return;
            }
            let Some(u) = ui_w.upgrade() else { return };
            let mut s = st.borrow_mut();
            if (s.sheet_view.viewport_w - vw).abs() < 1.0 && (s.sheet_view.viewport_h - vh).abs() < 1.0 {
                return;
            }
            s.sheet_view.viewport_w = vw;
            s.sheet_view.viewport_h = vh;
            sheet_sync_viewport(&u, &mut s, &eng, false);
        });
    }
    {
        let st = state.clone();
        let eng = engine.clone();
        let ui_w = ui_weak.clone();
        ui.on_sheet_scroll(move |dx, dy, _shift| {
            let Some(u) = ui_w.upgrade() else { return };
            let mut s = st.borrow_mut();
            if s.active_doc.as_ref().map(|d| d.kind) != Some(DocumentKind::Sheets) {
                return;
            }
            let mult = 1.6f32;
            s.sheet_view.scroll_x += dx * mult;
            s.sheet_view.scroll_y += dy * mult;
            sheet_sync_viewport(&u, &mut s, &eng, false);
        });
    }
    {
        let st = state.clone();
        let eng = engine.clone();
        let ui_w = ui_weak.clone();
        ui.on_sheet_scroll_to_frac(move |fx, fy| {
            let Some(u) = ui_w.upgrade() else { return };
            let mut s = st.borrow_mut();
            if s.active_doc.as_ref().map(|d| d.kind) != Some(DocumentKind::Sheets) {
                return;
            }
            let vw = s.sheet_view.viewport_w.max(120.0);
            let vh = s.sheet_view.viewport_h.max(80.0);
            if fx >= 0.0 {
                let max_sx = (s.sheet_view.content_w() - vw).max(0.0);
                s.sheet_view.scroll_x = fx.clamp(0.0, 1.0) * max_sx;
            }
            if fy >= 0.0 {
                let max_sy = (s.sheet_view.content_h() - vh).max(0.0);
                s.sheet_view.scroll_y = fy.clamp(0.0, 1.0) * max_sy;
            }
            sheet_sync_viewport(&u, &mut s, &eng, false);
        });
    }
    {
        let st = state.clone();
        let eng = engine.clone();
        let ui_w = ui_weak.clone();
        ui.on_sheet_pointer_down(move |lx, ly, shift| {
            let Some(u) = ui_w.upgrade() else { return };
            let mut s = st.borrow_mut();
            if s.active_doc.as_ref().map(|d| d.kind) != Some(DocumentKind::Sheets) {
                return;
            }
            sheet_commit_if_editing(&u, &mut s, &eng);
            let r = s.sheet_view.row_at_y(ly + s.sheet_view.scroll_y);
            let c = s.sheet_view.col_at_x(lx + s.sheet_view.scroll_x);
            if shift {
                s.sheet_view.sel_end_row = r;
                s.sheet_view.sel_end_col = c;
                s.sheet_view.sel_row = r;
                s.sheet_view.sel_col = c;
            } else {
                s.sheet_view.sel_anchor_row = r;
                s.sheet_view.sel_anchor_col = c;
                s.sheet_view.sel_end_row = r;
                s.sheet_view.sel_end_col = c;
                s.sheet_view.sel_row = r;
                s.sheet_view.sel_col = c;
            }
            s.sheet_view.selecting = true;
            sheet_sync_viewport(&u, &mut s, &eng, false);
            sheet_sync_formula_and_format(&u, &mut s, &eng, true);
            sheet_update_selection_stats(&u, &mut s, &eng);
        });
    }
    {
        let st = state.clone();
        let eng = engine.clone();
        let ui_w = ui_weak.clone();
        ui.on_sheet_pointer_move(move |lx, ly| {
            let Some(u) = ui_w.upgrade() else { return };
            let mut s = st.borrow_mut();
            if !s.sheet_view.selecting {
                return;
            }
            let r = s.sheet_view.row_at_y(ly + s.sheet_view.scroll_y);
            let c = s.sheet_view.col_at_x(lx + s.sheet_view.scroll_x);
            if r == s.sheet_view.sel_end_row && c == s.sheet_view.sel_end_col {
                return;
            }
            s.sheet_view.sel_end_row = r;
            s.sheet_view.sel_end_col = c;
            s.sheet_view.sel_row = r;
            s.sheet_view.sel_col = c;
            sheet_sync_viewport(&u, &mut s, &eng, false);
            sheet_update_selection_stats(&u, &mut s, &eng);
        });
    }
    {
        let st = state.clone();
        ui.on_sheet_pointer_up(move || {
            st.borrow_mut().sheet_view.selecting = false;
        });
    }
    {
        let st = state.clone();
        let eng = engine.clone();
        let ui_w = ui_weak.clone();
        ui.on_sheet_double_click(move |lx, ly| {
            let Some(u) = ui_w.upgrade() else { return };
            let mut s = st.borrow_mut();
            let Some(doc_id) = s.active_doc.as_ref().filter(|d| d.kind == DocumentKind::Sheets).map(|d| d.id) else {
                return;
            };
            sheet_commit_if_editing(&u, &mut s, &eng);
            let r = s.sheet_view.row_at_y(ly + s.sheet_view.scroll_y);
            let c = s.sheet_view.col_at_x(lx + s.sheet_view.scroll_x);
            s.sheet_view.sel_row = r;
            s.sheet_view.sel_col = c;
            s.sheet_view.sel_anchor_row = r;
            s.sheet_view.sel_anchor_col = c;
            s.sheet_view.sel_end_row = r;
            s.sheet_view.sel_end_col = c;
            s.sheet_view.ensure_cell_visible(r, c, false);
            let raw = eng.sheet_input(doc_id, s.active_sheet, r, c).unwrap_or_default();
            s.sheet_view.edit_original = raw.clone();
            s.sheet_view.editing = true;
            s.sheet_view.formula_dirty = false;
            u.set_formula_text(raw.into());
            sheet_sync_viewport(&u, &mut s, &eng, false);
            sheet_sync_formula_and_format(&u, &mut s, &eng, false);
            u.set_sheet_editing(true);
        });
    }
    {
        let st = state.clone();
        let eng = engine.clone();
        let ui_w = ui_weak.clone();
        ui.on_sheet_col_header_click(move |col, shift| {
            let Some(u) = ui_w.upgrade() else { return };
            let mut s = st.borrow_mut();
            if col < 0 || s.active_doc.as_ref().map(|d| d.kind) != Some(DocumentKind::Sheets) {
                return;
            }
            sheet_commit_if_editing(&u, &mut s, &eng);
            let c = (col as u32).min(s.sheet_view.total_cols.saturating_sub(1));
            let last_r = s.sheet_view.total_rows.saturating_sub(1);
            if shift {
                s.sheet_view.sel_end_col = c;
                s.sheet_view.sel_end_row = last_r;
                s.sheet_view.sel_col = c;
            } else {
                s.sheet_view.sel_anchor_row = 0;
                s.sheet_view.sel_anchor_col = c;
                s.sheet_view.sel_end_row = last_r;
                s.sheet_view.sel_end_col = c;
                s.sheet_view.sel_row = 0;
                s.sheet_view.sel_col = c;
            }
            sheet_sync_viewport(&u, &mut s, &eng, false);
            sheet_sync_formula_and_format(&u, &mut s, &eng, true);
            sheet_update_selection_stats(&u, &mut s, &eng);
        });
    }
    {
        let st = state.clone();
        let eng = engine.clone();
        let ui_w = ui_weak.clone();
        ui.on_sheet_row_header_click(move |row, shift| {
            let Some(u) = ui_w.upgrade() else { return };
            let mut s = st.borrow_mut();
            if row < 0 || s.active_doc.as_ref().map(|d| d.kind) != Some(DocumentKind::Sheets) {
                return;
            }
            sheet_commit_if_editing(&u, &mut s, &eng);
            let r = (row as u32).min(s.sheet_view.total_rows.saturating_sub(1));
            let last_c = s.sheet_view.total_cols.saturating_sub(1);
            if shift {
                s.sheet_view.sel_end_row = r;
                s.sheet_view.sel_end_col = last_c;
                s.sheet_view.sel_row = r;
            } else {
                s.sheet_view.sel_anchor_row = r;
                s.sheet_view.sel_anchor_col = 0;
                s.sheet_view.sel_end_row = r;
                s.sheet_view.sel_end_col = last_c;
                s.sheet_view.sel_row = r;
                s.sheet_view.sel_col = 0;
            }
            sheet_sync_viewport(&u, &mut s, &eng, false);
            sheet_sync_formula_and_format(&u, &mut s, &eng, true);
            sheet_update_selection_stats(&u, &mut s, &eng);
        });
    }
    {
        ui.on_sheet_col_resize_begin(move |_col| {});
    }
    {
        let st = state.clone();
        let eng = engine.clone();
        let ui_w = ui_weak.clone();
        ui.on_sheet_col_resize_drag(move |col, dx| {
            if col < 0 || dx.abs() < 0.1 {
                return;
            }
            let Some(u) = ui_w.upgrade() else { return };
            let mut s = st.borrow_mut();
            let c = col as usize;
            let Some(slot) = s.sheet_view.col_widths_px.get_mut(c) else {
                return;
            };
            let next_w = (*slot + dx).clamp(SHEET_MIN_COL_W, SHEET_MAX_COL_W);
            *slot = next_w;
            s.sheet_view.rebuild_offsets();
            sheet_sync_viewport(&u, &mut s, &eng, false);
        });
    }
    {
        let st = state.clone();
        let eng = engine.clone();
        let ui_w = ui_weak.clone();
        ui.on_sheet_col_resize_end(move |col| {
            let mut s = st.borrow_mut();
            if col < 0 {
                return;
            }
            let c = col as usize;
            let Some((doc_id, sheet)) = s.active_doc.as_ref().filter(|d| d.kind == DocumentKind::Sheets).map(|d| (d.id, s.active_sheet)) else {
                return;
            };
            let Some(&w) = s.sheet_view.col_widths_px.get(c) else {
                return;
            };
            let label = col_label(c as u32);
            let _ = eng.sheet_command(
                doc_id,
                sheet,
                CellSpan { row0: 0, col0: c as u32, row1: 0, col1: c as u32 },
                "home.columnWidth",
                serde_json::json!({ "cols": format!("{label}:{label}"), "width": w.clamp(24.0, 1800.0) }),
            );
            if let Ok(info) = eng.document(doc_id) {
                if let Some(u) = ui_w.upgrade() {
                    sync_doc_meta(&u, &info);
                }
                s.active_doc = Some(info);
            }
        });
    }
    {
        let st = state.clone();
        let eng = engine.clone();
        let ui_w = ui_weak.clone();
        ui.on_sheet_col_autofit(move |col| {
            if col < 0 {
                return;
            }
            let Some(u) = ui_w.upgrade() else { return };
            let mut s = st.borrow_mut();
            let c = col as usize;
            let Some((doc_id, sheet)) = s.active_doc.as_ref().filter(|d| d.kind == DocumentKind::Sheets).map(|d| (d.id, s.active_sheet)) else {
                return;
            };
            if c >= s.sheet_view.col_widths_px.len() {
                return;
            }
            let measure = |text: &str, bold: bool| -> f32 {
                let raw: f32 = text
                    .chars()
                    .map(|ch| {
                        if !ch.is_ascii() {
                            9.6
                        } else if ch.is_ascii_uppercase() || ch.is_ascii_digit() {
                            7.4
                        } else {
                            6.2
                        }
                    })
                    .sum();
                raw * (if bold { 1.08 } else { 1.0 }) + 22.0
            };
            let mut best = measure(&col_label(col as u32), true);
            for (&(_, cc), cv) in &s.sheet_view.visible_cells {
                if cc == col as u32 {
                    best = best.max(measure(&cv.text, cv.bold));
                }
            }
            let sample_rows = s.sheet_view.total_rows.clamp(1, 300);
            if let Ok(cells) = eng.sheet_cells_range(doc_id, sheet, 0, sample_rows, col as u32, 1) {
                for cv in cells {
                    best = best.max(measure(&cv.text, cv.bold));
                }
            }
            let fitted = best.clamp(56.0, 520.0);
            s.sheet_view.col_widths_px[c] = fitted;
            s.sheet_view.rebuild_offsets();
            let label = col_label(col as u32);
            let _ = eng.sheet_command(
                doc_id,
                sheet,
                CellSpan { row0: 0, col0: col as u32, row1: 0, col1: col as u32 },
                "home.columnWidth",
                serde_json::json!({ "cols": format!("{label}:{label}"), "width": fitted }),
            );
            sheet_sync_viewport(&u, &mut s, &eng, false);
            if let Ok(info) = eng.document(doc_id) {
                sync_doc_meta(&u, &info);
                s.active_doc = Some(info);
            }
        });
    }
    {
        let st = state.clone();
        let eng = engine.clone();
        let ui_w = ui_weak.clone();
        ui.on_sheet_begin_edit(move |initial, replace| {
            let Some(u) = ui_w.upgrade() else { return };
            let mut s = st.borrow_mut();
            let Some(doc_id) = s.active_doc.as_ref().filter(|d| d.kind == DocumentKind::Sheets).map(|d| d.id) else {
                return;
            };
            if replace {
                let mut chars = initial.chars();
                let (Some(ch), None) = (chars.next(), chars.next()) else {
                    return;
                };
                if ch.is_control() || ('\u{E000}'..='\u{F8FF}').contains(&ch) {
                    return;
                }
            }
            let (r, c) = (s.sheet_view.sel_row, s.sheet_view.sel_col);
            let raw = eng.sheet_input(doc_id, s.active_sheet, r, c).unwrap_or_default();
            s.sheet_view.edit_original = raw.clone();
            s.sheet_view.editing = true;
            s.sheet_view.formula_dirty = false;
            s.sheet_view.ensure_cell_visible(r, c, false);
            u.set_formula_text(if replace { initial } else { raw.into() });
            sheet_sync_viewport(&u, &mut s, &eng, false);
            u.set_sheet_editing(true);
        });
    }
    {
        let st = state.clone();
        let eng = engine.clone();
        let ui_w = ui_weak.clone();
        ui.on_sheet_commit_edit(move |val, dr, dc| {
            let Some(u) = ui_w.upgrade() else { return };
            let mut s = st.borrow_mut();
            let Some(doc_id) = s.active_doc.as_ref().filter(|d| d.kind == DocumentKind::Sheets).map(|d| d.id) else {
                return;
            };
            let (r, c) = (s.sheet_view.sel_row, s.sheet_view.sel_col);
            let was_editing = s.sheet_view.editing || s.sheet_view.formula_dirty;
            let original = std::mem::take(&mut s.sheet_view.edit_original);
            s.sheet_view.editing = false;
            s.sheet_view.formula_dirty = false;
            u.set_sheet_editing(false);
            let text = val.to_string();
            let changed = eng.sheet_input(doc_id, s.active_sheet, r, c).map(|cur| text != cur).unwrap_or(text != original);
            if was_editing && changed {
                if let Err(e) = eng.sheet_set_cell(doc_id, s.active_sheet, r, c, &text) {
                    show_toast(&u, &mut s, e.to_string(), true);
                    return;
                }
                if let Ok(info) = eng.document(doc_id) {
                    sync_doc_meta(&u, &info);
                    s.active_doc = Some(info);
                }
            }
            if dr != 0 || dc != 0 {
                let nr = (r as i64 + dr as i64).clamp(0, s.sheet_view.total_rows.saturating_sub(1) as i64) as u32;
                let nc = (c as i64 + dc as i64).clamp(0, s.sheet_view.total_cols.saturating_sub(1) as i64) as u32;
                s.sheet_view.sel_row = nr;
                s.sheet_view.sel_col = nc;
                s.sheet_view.sel_anchor_row = nr;
                s.sheet_view.sel_anchor_col = nc;
                s.sheet_view.sel_end_row = nr;
                s.sheet_view.sel_end_col = nc;
                s.sheet_view.ensure_cell_visible(nr, nc, false);
            }
            sheet_sync_viewport(&u, &mut s, &eng, true);
            sheet_sync_formula_and_format(&u, &mut s, &eng, true);
            sheet_update_selection_stats(&u, &mut s, &eng);
        });
    }
    {
        let st = state.clone();
        let eng = engine.clone();
        let ui_w = ui_weak.clone();
        ui.on_sheet_cancel_edit(move || {
            let Some(u) = ui_w.upgrade() else { return };
            let mut s = st.borrow_mut();
            s.sheet_view.editing = false;
            s.sheet_view.formula_dirty = false;
            s.sheet_view.edit_original.clear();
            u.set_sheet_editing(false);
            sheet_sync_formula_and_format(&u, &mut s, &eng, true);
        });
    }
    {
        let st = state.clone();
        ui.on_sheet_formula_edited(move || {
            st.borrow_mut().sheet_view.formula_dirty = true;
        });
    }
    {
        let st = state.clone();
        let eng = engine.clone();
        let ui_w = ui_weak.clone();
        ui.on_sheet_move_selection(move |dr, dc, shift| {
            let Some(u) = ui_w.upgrade() else { return };
            let mut s = st.borrow_mut();
            if s.active_doc.as_ref().map(|d| d.kind) != Some(DocumentKind::Sheets) {
                return;
            }
            let max_r = s.sheet_view.total_rows.saturating_sub(1) as i64;
            let max_c = s.sheet_view.total_cols.saturating_sub(1) as i64;
            let nr = (s.sheet_view.sel_row as i64 + dr as i64).clamp(0, max_r) as u32;
            let nc = (s.sheet_view.sel_col as i64 + dc as i64).clamp(0, max_c) as u32;
            s.sheet_view.sel_row = nr;
            s.sheet_view.sel_col = nc;
            s.sheet_view.sel_end_row = nr;
            s.sheet_view.sel_end_col = nc;
            if !shift {
                s.sheet_view.sel_anchor_row = nr;
                s.sheet_view.sel_anchor_col = nc;
            }
            s.sheet_view.ensure_cell_visible(nr, nc, false);
            sheet_sync_viewport(&u, &mut s, &eng, false);
            sheet_sync_formula_and_format(&u, &mut s, &eng, true);
            sheet_update_selection_stats(&u, &mut s, &eng);
        });
    }
    {
        let st = state.clone();
        let eng = engine.clone();
        let ui_w = ui_weak.clone();
        ui.on_sheet_clear_selection(move || {
            let Some(u) = ui_w.upgrade() else { return };
            let mut s = st.borrow_mut();
            let Some(doc_id) = s.active_doc.as_ref().filter(|d| d.kind == DocumentKind::Sheets).map(|d| d.id) else {
                return;
            };
            let span = s.sheet_view.selection_span();
            match eng.sheet_command(doc_id, s.active_sheet, span, "edit.clearContents", serde_json::json!({})) {
                Ok(_) => {
                    sheet_sync_viewport(&u, &mut s, &eng, true);
                    sheet_sync_formula_and_format(&u, &mut s, &eng, true);
                    sheet_update_selection_stats(&u, &mut s, &eng);
                    if let Ok(info) = eng.document(doc_id) {
                        sync_doc_meta(&u, &info);
                        s.active_doc = Some(info);
                    }
                }
                Err(e) => show_toast(&u, &mut s, e.to_string(), true),
            }
        });
    }
    {
        let st = state.clone();
        let eng = engine.clone();
        let ui_w = ui_weak.clone();
        ui.on_sheet_format(move |kind, value| {
            let Some(u) = ui_w.upgrade() else { return };
            let mut s = st.borrow_mut();
            sheet_commit_if_editing(&u, &mut s, &eng);
            let Some(doc_id) = s.active_doc.as_ref().filter(|d| d.kind == DocumentKind::Sheets).map(|d| d.id) else {
                return;
            };
            let span = s.sheet_view.selection_span();
            let (cmd, params) = match kind.as_str() {
                "bold" => ("home.bold", serde_json::json!({})),
                "italic" => ("home.italic", serde_json::json!({})),
                "align" => match value.as_str() {
                    "center" => ("home.alignCenter", serde_json::json!({})),
                    "right" => ("home.alignRight", serde_json::json!({})),
                    _ => ("home.alignLeft", serde_json::json!({})),
                },
                "fill" => ("home.fillColor", serde_json::json!({ "color": value.as_str() })),
                "ink" => ("home.fontColor", serde_json::json!({ "color": value.as_str() })),
                _ => return,
            };
            match eng.sheet_command(doc_id, s.active_sheet, span, cmd, params) {
                Ok(_) => {
                    sheet_sync_viewport(&u, &mut s, &eng, true);
                    sheet_sync_formula_and_format(&u, &mut s, &eng, false);
                    if let Ok(info) = eng.document(doc_id) {
                        sync_doc_meta(&u, &info);
                        s.active_doc = Some(info);
                    }
                }
                Err(e) => show_toast(&u, &mut s, e.to_string(), true),
            }
        });
    }
    {
        let st = state.clone();
        let eng = engine.clone();
        let ui_w = ui_weak.clone();
        ui.on_sheet_structure(move |action| {
            let Some(u) = ui_w.upgrade() else { return };
            let mut s = st.borrow_mut();
            sheet_commit_if_editing(&u, &mut s, &eng);
            let Some(doc_id) = s.active_doc.as_ref().filter(|d| d.kind == DocumentKind::Sheets).map(|d| d.id) else {
                return;
            };
            let span = s.sheet_view.selection_span();
            let col_l = col_label(s.sheet_view.sel_col);
            let (cmd, params, msg, reload_axes) = match action.as_str() {
                "insert_row" => {
                    ("home.insertRows", serde_json::json!({ "rows": format!("{}:{}", span.row0 + 1, span.row1 + 1) }), "Inserted row(s)", false)
                }
                "delete_row" => {
                    ("home.deleteRows", serde_json::json!({ "rows": format!("{}:{}", span.row0 + 1, span.row1 + 1) }), "Deleted row(s)", false)
                }
                "insert_col" => (
                    "home.insertColumns",
                    serde_json::json!({ "cols": format!("{}:{}", col_label(span.col0), col_label(span.col1)) }),
                    "Inserted column(s)",
                    true,
                ),
                "delete_col" => (
                    "home.deleteColumns",
                    serde_json::json!({ "cols": format!("{}:{}", col_label(span.col0), col_label(span.col1)) }),
                    "Deleted column(s)",
                    true,
                ),
                "sort_asc" => ("data.sortAscending", serde_json::json!({ "column": col_l }), "Sorted column A → Z", false),
                "sort_desc" => ("data.sortDescending", serde_json::json!({ "column": col_l }), "Sorted column Z → A", false),
                _ => return,
            };
            match eng.sheet_command(doc_id, s.active_sheet, span, cmd, params) {
                Ok(_) => {
                    sheet_reload_metadata_and_view(&u, &mut s, &eng, reload_axes);
                    show_toast(&u, &mut s, msg, false);
                }
                Err(e) => show_toast(&u, &mut s, e.to_string(), true),
            }
        });
    }

    #[cfg(target_os = "windows")]
    {
        let st = state.clone();
        ui.on_viewer_canvas_origin_changed(move |cx, cy| {
            let mut s = st.borrow_mut();
            s.canvas_origin_x = cx;
            s.canvas_origin_y = cy;
        });
    }

    // Drag-and-drop file opening via winit (and native Windows touch/pinch gestures).
    {
        let st = state.clone();
        let w = worker.clone();
        let rc = req_counter.clone();
        let ui_w = ui_weak.clone();
        #[cfg(target_os = "windows")]
        let mut win_pinch = windows_gestures::WindowsPinch::new();
        ui.window().on_winit_window_event(move |win, event| {
            #[cfg(target_os = "windows")]
            {
                let pinch_out = match event {
                    WindowEvent::Touch(touch) => {
                        let can_zoom = ui_w.upgrade().is_some_and(|u| u.get_active_tab() == 1 && !u.get_presenting() && u.get_doc_kind_id() != 3);
                        if can_zoom {
                            win_pinch.on_touch(touch, f64::from(win.scale_factor()))
                        } else {
                            let _ = win_pinch.on_touch(touch, f64::from(win.scale_factor()));
                            (None, false)
                        }
                    }
                    WindowEvent::PinchGesture { delta, phase, .. } => {
                        let can_zoom = ui_w.upgrade().is_some_and(|u| u.get_active_tab() == 1 && !u.get_presenting() && u.get_doc_kind_id() != 3);
                        if can_zoom {
                            let ev = win_pinch.on_pinch_gesture(*delta, *phase);
                            (ev, ev.is_some())
                        } else {
                            (None, false)
                        }
                    }
                    _ => (None, false),
                };
                let (maybe_pinch, prevent_default) = pinch_out;
                if let Some(pinch_ev) = maybe_pinch {
                    if let Some(u) = ui_w.upgrade() {
                        match pinch_ev {
                            windows_gestures::PinchEvent::Begin { center_win } => {
                                let mut s = st.borrow_mut();
                                s.zoom_anim_active = false;
                                s.zoom_anim_timer.stop();
                                s.pinch_active = true;
                                s.pinch_start_zoom = s.zoom_f;
                                cancel_renders_for_zoom(&mut s, &w);
                                if let Some((wx, wy)) = center_win {
                                    s.last_cursor_canvas_x = (wx - s.canvas_origin_x).clamp(0.0, s.last_viewport_w.max(100.0));
                                    s.last_cursor_canvas_y = (wy - s.canvas_origin_y).clamp(0.0, s.last_viewport_h.max(100.0));
                                }
                            }
                            windows_gestures::PinchEvent::Update { scale, center_win } => {
                                let changed = {
                                    let mut s = st.borrow_mut();
                                    if !s.pinch_active {
                                        false
                                    } else {
                                        let target = (s.pinch_start_zoom * scale).round().clamp(MIN_ZOOM_PCT as f32, MAX_ZOOM_PCT as f32);
                                        let (ax, ay) = match center_win {
                                            Some((wx, wy)) => {
                                                let cx = (wx - s.canvas_origin_x).clamp(0.0, s.last_viewport_w.max(100.0));
                                                let cy = (wy - s.canvas_origin_y).clamp(0.0, s.last_viewport_h.max(100.0));
                                                s.last_cursor_canvas_x = cx;
                                                s.last_cursor_canvas_y = cy;
                                                (cx, cy)
                                            }
                                            None => (
                                                s.last_cursor_canvas_x.clamp(0.0, s.last_viewport_w.max(100.0)),
                                                s.last_cursor_canvas_y.clamp(0.0, s.last_viewport_h.max(100.0)),
                                            ),
                                        };
                                        cancel_renders_for_zoom(&mut s, &w);
                                        reveal_pill(&u, &mut s);
                                        apply_zoom_anchored(&u, &mut s, target, ax, ay)
                                    }
                                };
                                if changed {
                                    schedule_visible_renders(&ui_w, &st, &w, &rc, ZOOM_SETTLE_DEBOUNCE_MS);
                                }
                            }
                            windows_gestures::PinchEvent::End { cancelled } => {
                                let restore = {
                                    let mut s = st.borrow_mut();
                                    if !s.pinch_active {
                                        None
                                    } else {
                                        s.pinch_active = false;
                                        if cancelled {
                                            let prev = s.pinch_start_zoom;
                                            let ax = s.last_cursor_canvas_x.clamp(0.0, s.last_viewport_w.max(100.0));
                                            let ay = s.last_cursor_canvas_y.clamp(0.0, s.last_viewport_h.max(100.0));
                                            Some((prev, ax, ay))
                                        } else {
                                            None
                                        }
                                    }
                                };
                                if let Some((prev, ax, ay)) = restore {
                                    let mut s = st.borrow_mut();
                                    apply_zoom_anchored(&u, &mut s, prev, ax, ay);
                                }
                                schedule_visible_renders(&ui_w, &st, &w, &rc, ZOOM_SETTLE_DEBOUNCE_MS);
                            }
                        }
                    }
                }
                if prevent_default {
                    return EventResult::PreventDefault;
                }
            }
            let _ = (&win, &rc);
            match event {
                WindowEvent::HoveredFile(path) => {
                    if let Some(u) = ui_w.upgrade() {
                        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                        u.set_drag_overlay_text(name.into());
                        u.set_drag_overlay_visible(true);
                    }
                    EventResult::Propagate
                }
                WindowEvent::HoveredFileCancelled => {
                    if let Some(u) = ui_w.upgrade() {
                        u.set_drag_overlay_visible(false);
                    }
                    EventResult::Propagate
                }
                WindowEvent::DroppedFile(path) => {
                    if let Some(u) = ui_w.upgrade() {
                        u.set_drag_overlay_visible(false);
                        if path.is_file() {
                            let abs = std::fs::canonicalize(path).unwrap_or_else(|_| path.clone());
                            w.send(WorkerJob::OpenFile { path: abs.to_string_lossy().into_owned(), password: None });
                        } else {
                            show_toast(&u, &mut st.borrow_mut(), "Please drop a file, not a folder", true);
                        }
                    }
                    EventResult::PreventDefault
                }
                _ => EventResult::Propagate,
            }
        });
    }

    // Native Wayland two-finger pinch-to-zoom (`zwp_pointer_gestures_v1`) on a dedicated
    // EventQueue polled non-blockingly on the UI thread (graceful no-op on X11 or unsupported compositors).
    #[cfg(target_os = "linux")]
    let wayland_pinch: Rc<RefCell<Option<wayland_gestures::WaylandPinch>>> = Rc::new(RefCell::new(None));
    #[cfg(target_os = "linux")]
    let wayland_poll_timer = Timer::default();
    #[cfg(target_os = "linux")]
    let wayland_attach_timer = Timer::default();
    #[cfg(target_os = "linux")]
    {
        let wp_slot = wayland_pinch.clone();
        let st = state.clone();
        let w = worker.clone();
        let rc = req_counter.clone();
        let ui_w = ui_weak.clone();
        wayland_attach_timer.start(TimerMode::SingleShot, Duration::from_millis(80), move || {
            let Some(u) = ui_w.upgrade() else { return };
            let handles = u.window().with_winit_window(|win| {
                let d = match win.display_handle().ok()?.as_raw() {
                    RawDisplayHandle::Wayland(h) => h.display.as_ptr(),
                    _ => return None,
                };
                let s = win.window_handle().ok().and_then(|wh| match wh.as_raw() {
                    RawWindowHandle::Wayland(h) => Some(h.surface.as_ptr()),
                    _ => None,
                });
                Some((d, s))
            });
            let Some(Some((wl_display, wl_surface))) = handles else {
                return;
            };
            let attached = unsafe { wayland_gestures::WaylandPinch::from_raw_wayland(wl_display, wl_surface) };
            *wp_slot.borrow_mut() = attached;
            let _ = (&st, &w, &rc);
        });
    }
    #[cfg(target_os = "linux")]
    {
        let wp_slot = wayland_pinch.clone();
        let st = state.clone();
        let w = worker.clone();
        let rc = req_counter.clone();
        let ui_w = ui_weak.clone();
        let mut events = Vec::new();
        wayland_poll_timer.start(TimerMode::Repeated, Duration::from_millis(16), move || {
            let Some(u) = ui_w.upgrade() else { return };
            events.clear();
            {
                let mut slot = wp_slot.borrow_mut();
                let Some(wp) = slot.as_mut() else { return };
                wp.poll(&mut events);
            }
            if events.is_empty() {
                return;
            }
            if u.get_active_tab() != 1 || u.get_presenting() || u.get_doc_kind_id() == 3 {
                st.borrow_mut().pinch_active = false;
                return;
            }
            for ev in events.drain(..) {
                match ev {
                    wayland_gestures::PinchEvent::Begin { fingers: 2 } => {
                        let mut s = st.borrow_mut();
                        s.pinch_active = true;
                        s.pinch_start_zoom = s.zoom_f;
                        cancel_renders_for_zoom(&mut s, &w);
                    }
                    wayland_gestures::PinchEvent::Update { scale } => {
                        let changed = {
                            let mut s = st.borrow_mut();
                            if !s.pinch_active {
                                false
                            } else {
                                let target = (s.pinch_start_zoom * scale).round().clamp(MIN_ZOOM_PCT as f32, MAX_ZOOM_PCT as f32);
                                let ax = s.last_cursor_canvas_x.clamp(0.0, s.last_viewport_w.max(100.0));
                                let ay = s.last_cursor_canvas_y.clamp(0.0, s.last_viewport_h.max(100.0));
                                cancel_renders_for_zoom(&mut s, &w);
                                reveal_pill(&u, &mut s);
                                apply_zoom_anchored(&u, &mut s, target, ax, ay)
                            }
                        };
                        if changed {
                            schedule_visible_renders(&ui_w, &st, &w, &rc, ZOOM_SETTLE_DEBOUNCE_MS);
                        }
                    }
                    wayland_gestures::PinchEvent::End { cancelled } => {
                        let restore = {
                            let mut s = st.borrow_mut();
                            if !s.pinch_active {
                                None
                            } else {
                                s.pinch_active = false;
                                if cancelled {
                                    let prev = s.pinch_start_zoom;
                                    let ax = s.last_cursor_canvas_x.clamp(0.0, s.last_viewport_w.max(100.0));
                                    let ay = s.last_cursor_canvas_y.clamp(0.0, s.last_viewport_h.max(100.0));
                                    Some((prev, ax, ay))
                                } else {
                                    None
                                }
                            }
                        };
                        if let Some((prev, ax, ay)) = restore {
                            let mut s = st.borrow_mut();
                            apply_zoom_anchored(&u, &mut s, prev, ax, ay);
                        }
                        schedule_visible_renders(&ui_w, &st, &w, &rc, ZOOM_SETTLE_DEBOUNCE_MS);
                    }
                    _ => {}
                }
            }
        });
    }

    wire_modal_backdrop(&ui, &ui_weak, &worker, &backdrop_req_id);

    ui.run()?;
    #[cfg(target_os = "linux")]
    drop(wayland_poll_timer);
    #[cfg(target_os = "linux")]
    drop(wayland_attach_timer);
    #[cfg(target_os = "linux")]
    drop(wayland_pinch);
    worker.send(WorkerJob::Shutdown);
    engine.release_memory();
    Ok(())
}

fn wire_modal_backdrop(ui: &MainWindow, ui_weak: &Weak<MainWindow>, worker: &Arc<WorkerPool>, backdrop_req_id: &Arc<AtomicU64>) {
    {
        let bri = backdrop_req_id.clone();
        let w = worker.clone();
        let ui_w = ui_weak.clone();
        ui.on_modal_backdrop_requested(move || {
            let Some(u) = ui_w.upgrade() else { return };
            // Use an AtomicU64 outside AppState so synchronous `changed any-modal-open`
            // callbacks never re-enter or collide with an active RefCell borrow.
            let req_id = bri.fetch_add(1, Ordering::AcqRel).wrapping_add(1);
            u.set_modal_backdrop_ready(false);
            u.set_modal_backdrop_image(Image::default());
            if u.get_clean_appearance() || !u.get_any_modal_open() {
                return;
            }
            u.set_modal_overlay_suppressed(true);
            let snap = u.window().take_snapshot();
            u.set_modal_overlay_suppressed(false);
            match snap {
                Ok(buf) => {
                    let bytes = buf.as_bytes();
                    let valid = (buf.width() as usize)
                        .checked_mul(buf.height() as usize)
                        .and_then(|px| px.checked_mul(4))
                        .is_some_and(|need| need > 0 && bytes.len() >= need);
                    if valid {
                        let image = artefact::RenderedImage { width: buf.width(), height: buf.height(), rgba: bytes.to_vec() };
                        w.send(WorkerJob::BlurBackdrop { image, request_id: req_id });
                    }
                }
                Err(e) => {
                    log::warn!("take_snapshot unavailable for modal backdrop: {e}");
                    u.set_modal_backdrop_ready(false);
                }
            }
        });
    }
    {
        let bri = backdrop_req_id.clone();
        let ui_w = ui_weak.clone();
        ui.on_modal_backdrop_clear(move || {
            bri.fetch_add(1, Ordering::AcqRel);
            if let Some(u) = ui_w.upgrade() {
                u.set_modal_backdrop_ready(false);
                u.set_modal_backdrop_image(Image::default());
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn make_temp_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("{}_test_{}_{}", models::APP_ID, label, uuid::Uuid::new_v4()));
        let _ = std::fs::create_dir_all(&dir);
        dir
    }

    fn crc32(bytes: &[u8]) -> u32 {
        let mut crc = 0xFFFF_FFFFu32;
        for &b in bytes {
            crc ^= u32::from(b);
            for _ in 0..8 {
                let mask = (crc & 1).wrapping_neg();
                crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
            }
        }
        !crc
    }

    /// Writes a minimal valid uncompressed (STORE) ZIP archive for DOCX smoke testing.
    fn write_stored_zip(path: &Path, entries: &[(&str, &[u8])]) -> std::io::Result<()> {
        let mut out = Vec::new();
        let mut cd = Vec::new();
        for &(name, data) in entries {
            let offset = out.len() as u32;
            let name_bytes = name.as_bytes();
            let crc = crc32(data);
            let size = data.len() as u32;
            // Local file header
            out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
            out.extend_from_slice(&20u16.to_le_bytes()); // version
            out.extend_from_slice(&0u16.to_le_bytes()); // flags
            out.extend_from_slice(&0u16.to_le_bytes()); // method STORE
            out.extend_from_slice(&0u16.to_le_bytes()); // time
            out.extend_from_slice(&0u16.to_le_bytes()); // date
            out.extend_from_slice(&crc.to_le_bytes());
            out.extend_from_slice(&size.to_le_bytes());
            out.extend_from_slice(&size.to_le_bytes());
            out.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes()); // extra len
            out.extend_from_slice(name_bytes);
            out.extend_from_slice(data);

            // Central directory header
            cd.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
            cd.extend_from_slice(&20u16.to_le_bytes());
            cd.extend_from_slice(&20u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&crc.to_le_bytes());
            cd.extend_from_slice(&size.to_le_bytes());
            cd.extend_from_slice(&size.to_le_bytes());
            cd.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u32.to_le_bytes());
            cd.extend_from_slice(&offset.to_le_bytes());
            cd.extend_from_slice(name_bytes);
        }
        let cd_offset = out.len() as u32;
        let cd_size = cd.len() as u32;
        out.extend_from_slice(&cd);
        let count = entries.len() as u16;
        // End of central directory
        out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&count.to_le_bytes());
        out.extend_from_slice(&count.to_le_bytes());
        out.extend_from_slice(&cd_size.to_le_bytes());
        out.extend_from_slice(&cd_offset.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        std::fs::write(path, out)
    }

    fn make_minimal_docx(path: &Path) {
        let content_types = br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>
</Types>"#;
        let rels = br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/>
</Relationships>"#;
        let doc = br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:body>
    <w:p><w:r><w:t>Hello Artefact DOCX</w:t></w:r></w:p>
  </w:body>
</w:document>"#;
        write_stored_zip(path, &[("[Content_Types].xml", content_types), ("_rels/.rels", rels), ("word/document.xml", doc)])
            .expect("write minimal docx");
    }

    fn make_minimal_pptx(path: &Path) {
        let mut pres = deckcraft_model::Presentation::default();
        let new_id = deckcraft_model::SlideId(pres.alloc_id().expect("slide id"));
        pres.slides.push(Arc::new(deckcraft_model::Slide { id: new_id, ..deckcraft_model::Slide::default() }));
        let bytes = deckcraft_pptx::export(&pres).expect("export minimal pptx");
        std::fs::write(path, bytes).expect("write minimal pptx");
    }

    #[test]
    fn ui_smoke_pages_modals_and_stale_backdrop() {
        i_slint_backend_testing::init_no_event_loop();
        let tmp = make_temp_dir("ui");
        let paths = AppPaths {
            settings_file: tmp.join("settings.json"),
            library_file: tmp.join("library.json"),
            config_dir: tmp.clone(),
            data_dir: tmp.clone(),
            cache_dir: tmp.clone(),
        };
        let engine = Arc::new(EngineBridge::new());
        let req_counter = Arc::new(AtomicU64::new(0));
        let backdrop_req_id = Arc::new(AtomicU64::new(0));
        let worker = Arc::new(WorkerPool::spawn(engine.clone(), |_| {}));
        let ui = MainWindow::new().expect("create MainWindow");
        let ui_weak = ui.as_weak();

        let grid_cols_model = Rc::new(VecModel::<GridColHeader>::default());
        let grid_rows_model = Rc::new(VecModel::<GridRowHeader>::default());
        let grid_cells_model = Rc::new(VecModel::<GridCellData>::default());
        let library = paths.load_library();
        let state = Rc::new(RefCell::new(AppState {
            paths,
            settings: AppSettings::default(),
            library,
            thumbs: HashMap::new(),
        failed_thumbs: HashSet::new(),
        skeleton_timer: Timer::default(),
            open_docs: Vec::new(),
            active_doc_idx: None,
            pending_close_doc_idx: None,
            closing_timers: HashMap::new(),
            tool_files: Vec::new(),
            toast_result_path: None,
            active_doc: None,
            active_doc_path: None,
            pending_password_path: None,
            doc_pages: Vec::new(),
            word_page_rotations: HashMap::new(),
            deck_session: None,
            doc_outline: Vec::new(),
            doc_comments: Vec::new(),
            search_query: String::new(),
            search_hits: Vec::new(),
            active_hit_idx: -1,
            page_manager_selected: HashSet::new(),
            sel_page: None,
            sel_anchor_glyph: None,
            sel_end_glyph: None,
            sel_rects: Vec::new(),
            sel_text: String::new(),
            sel_word_anchor: None,
            sel_word_focus: None,
            pending_markups: Vec::new(),
            ink_page: None,
            ink_stroke: Vec::new(),
            pdf_text_pos: None,
            added_texts: Vec::new(),
            sig_strokes: Vec::new(),
            form_widgets: Vec::new(),
            layout: DocLayout::default(),
            page_cache: PageCache::default(),
            view_mode: 0,
            last_visible_key: None,
            current_page: 0,
            zoom_pct: 100,
            zoom_f: 100.0,
            zoom_settling: false,
            settle_render_timer: Timer::default(),
            pill_hide_timer: Timer::default(),
            thumb_hide_timer: Timer::default(),
            thumb_preview_timer: Timer::default(),
            thumb_dragging: false,
            thumb_hovered: false,
            present_hide_timer: Timer::default(),
            present_pill_hovered: false,
            present_prev_fullscreen: false,
            hud_hovered: false,
            dragging: false,
            scroll_target_x: 0.0,
            scroll_target_y: 0.0,
            scroll_last_x: 0.0,
            scroll_last_y: 0.0,
            scroll_min_x: 0.0,
            scroll_min_y: 0.0,
            last_viewport_w: 1200.0,
            last_viewport_h: 800.0,
            last_cursor_canvas_x: 0.0,
            last_cursor_canvas_y: 0.0,
            pinch_active: false,
            pinch_start_zoom: 100.0,
            #[cfg(target_os = "windows")]
            canvas_origin_x: 0.0,
            #[cfg(target_os = "windows")]
            canvas_origin_y: 0.0,
            #[cfg(target_os = "windows")]
            zoom_target_f: 100.0,
            #[cfg(target_os = "windows")]
            zoom_anchor_x: 0.0,
            #[cfg(target_os = "windows")]
            zoom_anchor_y: 0.0,
            #[cfg(target_os = "windows")]
            zoom_anim_active: false,
            #[cfg(target_os = "windows")]
            zoom_anim_timer: Timer::default(),
            scroll_active: false,
            scroll_timer: Timer::default(),
            active_sheet: 0,
            sheets: Vec::new(),
            selected_row: 0,
            selected_col: 0,
            sheet_view: SheetViewState::default(),
            grid_cols_model,
            grid_rows_model,
            grid_cells_model,
            active_note_id: None,
            notes_view_mode: 0,
            notes_active_list_id: String::new(),
            notes_active_tag: String::new(),
            inspector_kind: 0,
            active_task_id: None,
            desk_filter: 0,
            desk_search: String::new(),
            last_page_text: String::new(),
            toast_timer: Timer::default(),
        }));

        // Wire exact production modal backdrop handlers + modal action callbacks
        wire_modal_backdrop(&ui, &ui_weak, &worker, &backdrop_req_id);
        {
            let st = state.clone();
            let ui_w = ui_weak.clone();
            ui.on_task_save(move |title, desc, list_id, due| {
                let mut s = st.borrow_mut();
                if let Some(tid) = s.active_task_id.clone() {
                    if let Some(t) = s.library.tasks.iter_mut().find(|t| t.id == tid) {
                        t.title = title.to_string();
                        t.description = desc.to_string();
                        t.list_id = list_id.to_string();
                        t.due_date = due.trim().to_string();
                        t.touch();
                    }
                    s.inspector_kind = 0;
                    if let Some(u) = ui_w.upgrade() {
                        sync_inspector(&u, &s);
                    }
                }
            });
        }
        {
            let st = state.clone();
            let ui_w = ui_weak.clone();
            ui.on_note_save(move |title, body, tone| {
                let mut s = st.borrow_mut();
                if let Some(id) = s.active_note_id.clone() {
                    if let Some(n) = s.library.notes.iter_mut().find(|n| n.id == id) {
                        n.title = title.to_string();
                        n.body = body.to_string();
                        n.tone = tone.clamp(0, 7);
                        n.touch();
                    }
                    s.inspector_kind = 0;
                    if let Some(u) = ui_w.upgrade() {
                        sync_inspector(&u, &s);
                    }
                }
            });
        }
        {
            let st = state.clone();
            let ui_w = ui_weak.clone();
            ui.on_notes_close_inspector(move || {
                let mut s = st.borrow_mut();
                s.inspector_kind = 0;
                if let Some(u) = ui_w.upgrade() {
                    sync_inspector(&u, &s);
                }
            });
        }
        {
            let ui_w = ui_weak.clone();
            ui.on_cancel_password(move || {
                if let Some(u) = ui_w.upgrade() {
                    u.set_password_modal_open(false);
                }
            });
        }
        {
            let ui_w = ui_weak.clone();
            ui.on_submit_password(move |_pw| {
                if let Some(u) = ui_w.upgrade() {
                    u.set_password_modal_open(false);
                }
            });
        }

        // Visit every top-level page in light, dark, and clean flat modes with non-zero layout & row checks
        ui.window().set_size(slint::PhysicalSize::new(1280, 860));
        ui.set_attribution_text(include_str!("../../../ATTRIBUTION.md").into());
        #[cfg(target_os = "linux")]
        ui.set_platform_label("Linux x86_64 · Slint + XDG Desktop Portals (ashpd)".into());
        #[cfg(target_os = "windows")]
        ui.set_platform_label("Windows x86_64 · Slint + Native Win32".into());
        #[cfg(not(any(target_os = "linux", target_os = "windows")))]
        ui.set_platform_label(format!("{} · Slint", std::env::consts::OS).into());
        ui.set_engine_version(engine.version().into());
        ui.set_app_name(models::APP_NAME.into());
        ui.set_app_version(env!("CARGO_PKG_VERSION").into());
        {
            let mut s = state.borrow_mut();
            s.library.recents.push(RecentFile {
                path: "/tmp/sample.pdf".into(),
                name: "sample.pdf".into(),
                kind: "PDF".into(),
                last_opened: chrono::Utc::now().timestamp_millis(),
                size_bytes: 1024,
                page_count: 3,
                last_page: 0,
                pinned: false,
            });
            sync_dashboard(&ui, &s);
            sync_notes_workspace(&ui, &s);
        }

        // Verify confirm-unsaved modal callbacks in the smoke test
        {
            let ui_w = ui_weak.clone();
            ui.on_confirm_close_unsaved_cancel(move || {
                if let Some(u) = ui_w.upgrade() {
                    u.set_confirm_unsaved_modal_open(false);
                }
            });
        }
        {
            let ui_w = ui_weak.clone();
            ui.on_confirm_close_unsaved_yes(move || {
                if let Some(u) = ui_w.upgrade() {
                    u.set_confirm_unsaved_modal_open(false);
                }
            });
        }

        for clean in [false, true] {
            ui.set_clean_appearance(clean);
            for dark in [false, true] {
                ui.set_dark_mode(dark);
                for tab in [0, 2, 3, 4] {
                    ui.set_active_tab(tab);
                    let rects: Vec<_> = i_slint_backend_testing::ElementHandle::find_by_element_type_name(&ui, "Rectangle").collect();
                    assert!(
                        rects.iter().any(|r| r.size().height > 100.0),
                        "expected non-zero container height on tab {tab} (dark={dark}, clean={clean})"
                    );
                    let visible_texts =
                        i_slint_backend_testing::ElementHandle::find_by_element_type_name(&ui, "Text").filter(|t| t.size().height > 0.0).count();
                    assert!(visible_texts >= 4, "expected >=4 visible text rows on tab {tab} (got {visible_texts}, dark={dark}, clean={clean})");
                }

                // Desk must have recent + note cards
                ui.set_active_tab(0);
                assert!(ui.get_recents().row_count() >= 1, "Desk recents should be populated");
                assert!(ui.get_desk_notes().row_count() >= 1, "Desk notes should be populated");

                // Notes two-pane layout must have populated lists/views
                ui.set_active_tab(2);
                let note_panels = i_slint_backend_testing::ElementHandle::find_by_element_type_name(&ui, "Rectangle")
                    .filter(|r| r.size().height > 200.0 && r.size().width > 160.0)
                    .count();
                assert!(note_panels >= 2, "Notes must render two non-collapsed panes (got {note_panels})");

                // Tools must render all 7 mixed-size bento tiles and omit removed Desk/Notes tiles
                ui.set_active_tab(3);
                let tool_labels: Vec<String> = i_slint_backend_testing::ElementHandle::find_by_element_type_name(&ui, "Text")
                    .filter(|t| t.size().height > 0.0)
                    .filter_map(|t| t.accessible_label().map(|s| s.to_string()))
                    .collect();
                assert!(tool_labels.len() >= 14, "Tools must render all 7 bento tool tiles (got {})", tool_labels.len());
                for removed in ["Desk Notes", "Pin Workspace", "Checklists"] {
                    assert!(!tool_labels.iter().any(|l| l == removed), "removed tile '{removed}' should not appear on Tools page");
                }

                // Settings two-panel layout: verify non-zero panel & detail heights + row counts in EVERY section
                ui.set_active_tab(4);
                assert!(ui.get_settings_nav_height() > 100.0, "Settings nav panel collapsed (dark={dark}, clean={clean})");
                assert!(ui.get_settings_content_height() > 100.0, "Settings content panel collapsed (dark={dark}, clean={clean})");
                let expected_sections = [(0, false, 5), (1, false, 3), (2, false, 2), (3, false, 3), (4, false, 10), (5, false, 6), (5, true, 1)];
                for (sec, licenses, expected_rows) in expected_sections {
                    ui.set_settings_section(sec);
                    ui.set_settings_show_licenses(licenses);
                    assert_eq!(
                        ui.get_settings_section_rows(),
                        expected_rows,
                        "unexpected row count for Settings section {sec} (licenses={licenses})"
                    );
                    assert!(
                        ui.get_settings_detail_height() > 80.0,
                        "Settings section {sec} (licenses={licenses}) collapsed to {}px (dark={dark}, clean={clean})",
                        ui.get_settings_detail_height()
                    );
                    let sec_texts =
                        i_slint_backend_testing::ElementHandle::find_by_element_type_name(&ui, "Text").filter(|t| t.size().height > 0.0).count();
                    assert!(
                        sec_texts >= expected_rows as usize,
                        "Settings section {sec} (licenses={licenses}) missing rendered text rows (got {sec_texts}, expected >= {expected_rows})"
                    );
                }
                ui.set_settings_section(0);
                ui.set_settings_show_licenses(false);
            }
        }
        ui.set_clean_appearance(false);
        ui.set_dark_mode(false);

        // Confirm unsaved close modal open/cancel/confirm
        ui.set_confirm_unsaved_modal_open(true);
        assert!(ui.get_any_modal_open());
        ui.invoke_modal_backdrop_requested();
        ui.invoke_confirm_close_unsaved_cancel();
        assert!(!ui.get_confirm_unsaved_modal_open());
        ui.invoke_modal_backdrop_clear();
        ui.set_confirm_unsaved_modal_open(true);
        ui.invoke_modal_backdrop_requested();
        ui.invoke_confirm_close_unsaved_yes();
        assert!(!ui.get_confirm_unsaved_modal_open());
        ui.invoke_modal_backdrop_clear();

        // Tool launcher options modal: open and close EVERY tool dialog (1..=7) + file reorder + toast result
        {
            let st = state.clone();
            let ui_w = ui_weak.clone();
            ui.on_tool_launch(move |kind_id| {
                let Some(u) = ui_w.upgrade() else { return };
                let Some(_kind) = worker::ToolKind::from_id(kind_id) else { return };
                let (title, subtitle, _) = tool_meta(kind_id);
                {
                    let mut s = st.borrow_mut();
                    s.tool_files.clear();
                    sync_tool_files(&u, &s);
                }
                u.set_tool_modal_kind(kind_id);
                u.set_tool_modal_title(title.into());
                u.set_tool_modal_subtitle(subtitle.into());
                u.set_tool_open_password("".into());
                u.set_tool_confirm_password("".into());
                u.set_tool_owner_password("".into());
                u.set_tool_show_password(false);
                u.set_tool_needs_owner_pw(false);
                u.set_tool_inline_error("".into());
                u.set_tool_running(false);
                u.set_tool_progress_text("".into());
                u.set_tool_progress_frac(0.0);
                u.set_tool_modal_open(true);
            });
        }
        {
            let st = state.clone();
            let ui_w = ui_weak.clone();
            ui.on_tool_close(move || {
                st.borrow_mut().tool_files.clear();
                if let Some(u) = ui_w.upgrade() {
                    u.set_tool_open_password("".into());
                    u.set_tool_confirm_password("".into());
                    u.set_tool_owner_password("".into());
                    u.set_tool_show_password(false);
                    u.set_tool_needs_owner_pw(false);
                    u.set_tool_inline_error("".into());
                    u.set_tool_running(false);
                    u.set_tool_modal_open(false);
                }
            });
        }
        {
            let st = state.clone();
            let ui_w = ui_weak.clone();
            ui.on_tool_remove_file(move |idx| {
                let Some(u) = ui_w.upgrade() else { return };
                let mut s = st.borrow_mut();
                let i = idx.max(0) as usize;
                if i < s.tool_files.len() {
                    s.tool_files.remove(i);
                    sync_tool_files(&u, &s);
                }
            });
        }
        {
            let st = state.clone();
            let ui_w = ui_weak.clone();
            ui.on_tool_move_file(move |idx, delta| {
                let Some(u) = ui_w.upgrade() else { return };
                let mut s = st.borrow_mut();
                let len = s.tool_files.len();
                let i = idx.max(0) as usize;
                if i >= len || len < 2 {
                    return;
                }
                let target = if delta < 0 {
                    if i == 0 {
                        return;
                    }
                    i - 1
                } else {
                    if i + 1 >= len {
                        return;
                    }
                    i + 1
                };
                s.tool_files.swap(i, target);
                sync_tool_files(&u, &s);
            });
        }
        ui.set_active_tab(3);
        for kind_id in 1..=7 {
            let kind = worker::ToolKind::from_id(kind_id).expect("valid tool kind");
            ui.invoke_tool_launch(kind_id);
            assert!(ui.get_tool_modal_open(), "tool {kind_id} modal did not open");
            assert!(ui.get_any_modal_open(), "tool {kind_id} must set any-modal-open");
            assert_eq!(ui.get_tool_modal_kind(), kind_id);
            assert!(!ui.get_tool_modal_title().is_empty());
            ui.invoke_modal_backdrop_requested();

            // Feed sample picked files and exercise reorder/remove on multi-file tools
            handle_worker_event(
                &ui_weak,
                &state,
                &engine,
                &worker,
                &req_counter,
                &backdrop_req_id,
                WorkerEvent::ToolFilesPicked { kind: kind.clone(), append: false, paths: vec!["/tmp/a.pdf".into(), "/tmp/b.pdf".into()] },
            );
            assert_eq!(ui.get_tool_files().row_count(), 2);
            ui.invoke_tool_move_file(0, 1);
            assert_eq!(state.borrow().tool_files.first().map(String::as_str), Some("/tmp/b.pdf"));
            ui.invoke_tool_remove_file(1);
            assert_eq!(ui.get_tool_files().row_count(), 1);

            // Simulate progress + completion -> closes dialog and shows "Open result" toast
            handle_worker_event(
                &ui_weak,
                &state,
                &engine,
                &worker,
                &req_counter,
                &backdrop_req_id,
                WorkerEvent::ToolProgress { kind: kind.clone(), message: "Working…".into(), fraction: 0.5 },
            );
            assert!(ui.get_tool_running());
            handle_worker_event(
                &ui_weak,
                &state,
                &engine,
                &worker,
                &req_counter,
                &backdrop_req_id,
                WorkerEvent::ToolFinished { kind, message: "Done".into(), result_path: "/tmp/out.pdf".into(), is_dir: kind_id == 2 },
            );
            assert!(!ui.get_tool_modal_open());
            assert!(ui.get_toast_visible());
            assert!(ui.get_toast_has_result());
            ui.invoke_modal_backdrop_clear();

            // Re-open and close cleanly via X/Cancel
            ui.invoke_tool_launch(kind_id);
            assert!(ui.get_tool_modal_open());
            ui.invoke_tool_close();
            assert!(!ui.get_tool_modal_open());
            assert!(!ui.get_any_modal_open());
        }

        // Verify Protect/Unlock subtitles, show/hide toggle, and inline-only errors (no toasts)
        assert_eq!(tool_meta(5).1, "Lock a PDF with a password so only people who know it can open it.");
        assert_eq!(tool_meta(6).1, "Save a copy of this PDF without a password.");
        ui.set_toast_visible(false);
        ui.set_toast_has_result(false);
        ui.invoke_tool_launch(6);
        assert!(ui.get_tool_modal_open());
        assert!(!ui.get_tool_needs_owner_pw());
        assert!(ui.get_tool_inline_error().is_empty());
        ui.set_tool_show_password(true);
        assert!(ui.get_tool_show_password());
        ui.set_tool_show_password(false);
        handle_worker_event(
            &ui_weak,
            &state,
            &engine,
            &worker,
            &req_counter,
            &backdrop_req_id,
            WorkerEvent::ToolUnlockError { needs_owner_password: false, message: "Incorrect password. Please try again.".into() },
        );
        assert!(ui.get_tool_modal_open());
        assert!(!ui.get_tool_needs_owner_pw());
        assert!(!ui.get_toast_visible(), "wrong password must stay inline with no toast");
        assert_eq!(ui.get_tool_inline_error(), "Incorrect password. Please try again.");
        handle_worker_event(
            &ui_weak,
            &state,
            &engine,
            &worker,
            &req_counter,
            &backdrop_req_id,
            WorkerEvent::ToolUnlockError {
                needs_owner_password: true,
                message: "This file has extra restrictions. Enter its owner password too.".into(),
            },
        );
        assert!(ui.get_tool_modal_open());
        assert!(ui.get_tool_needs_owner_pw());
        assert!(!ui.get_toast_visible(), "owner password prompt must stay inline with no toast");
        assert_eq!(ui.get_tool_inline_error(), "This file has extra restrictions. Enter its owner password too.");
        ui.invoke_tool_close();
        assert!(!ui.get_tool_modal_open());
        assert!(!ui.get_tool_needs_owner_pw());
        assert!(ui.get_tool_inline_error().is_empty());
        assert!(ui.get_tool_confirm_password().is_empty());
        assert!(ui.get_tool_owner_password().is_empty());
        assert!(!ui.get_tool_show_password());

        // Open and close every modal and invoke inner callbacks (including re-entrant borrows)
        ui.set_shortcuts_modal_open(true);
        assert!(ui.get_any_modal_open());
        ui.invoke_modal_backdrop_requested();
        ui.set_shortcuts_modal_open(false);
        assert!(!ui.get_any_modal_open());
        ui.invoke_modal_backdrop_clear();

        ui.set_page_manager_open(true);
        assert!(ui.get_any_modal_open());
        ui.invoke_modal_backdrop_requested();
        ui.invoke_page_manager_select_all();
        ui.invoke_page_manager_clear();
        ui.invoke_page_manager_rotate(90);
        ui.invoke_page_manager_move(-1);
        ui.invoke_page_manager_extract();
        ui.invoke_page_manager_delete_selected();
        ui.set_page_manager_open(false);
        ui.invoke_modal_backdrop_clear();

        ui.set_split_modal_open(true);
        assert!(ui.get_any_modal_open());
        ui.invoke_modal_backdrop_requested();
        ui.invoke_viewer_run_split(1);
        ui.set_split_modal_open(false);
        ui.invoke_modal_backdrop_clear();

        ui.set_signature_modal_open(true);
        assert!(ui.get_any_modal_open());
        ui.invoke_modal_backdrop_requested();
        ui.invoke_sig_clear();
        ui.invoke_sig_apply_drawn();
        ui.invoke_sig_apply_typed("Test".into());
        ui.set_signature_modal_open(false);
        ui.invoke_modal_backdrop_clear();

        ui.set_forms_modal_open(true);
        assert!(ui.get_any_modal_open());
        ui.invoke_modal_backdrop_requested();
        ui.invoke_form_apply_all();
        ui.set_forms_modal_open(false);
        ui.invoke_modal_backdrop_clear();

        ui.set_password_modal_open(true);
        assert!(ui.get_any_modal_open());
        ui.invoke_modal_backdrop_requested();
        ui.invoke_submit_password("secret".into());
        assert!(!ui.get_password_modal_open());
        ui.invoke_modal_backdrop_clear();
        ui.set_password_modal_open(true);
        ui.invoke_modal_backdrop_requested();
        ui.invoke_cancel_password();
        assert!(!ui.get_password_modal_open());
        ui.invoke_modal_backdrop_clear();

        // Task/checklist modal: Save + Close while AppState is mutably borrowed (Step 1 regression)
        ui.set_active_tab(2);
        let tid = {
            let s = state.borrow();
            s.library.tasks.first().map(|t| t.id.clone()).expect("seeded task")
        };
        {
            let mut s = state.borrow_mut();
            s.active_task_id = Some(tid);
            s.inspector_kind = 1;
            sync_inspector(&ui, &s);
            ui.invoke_modal_backdrop_requested();
        }
        assert!(ui.get_any_modal_open());
        ui.invoke_task_due_preset(1);
        ui.invoke_task_toggle_tag("Priority".into());
        ui.invoke_subtask_add("Item A".into());
        ui.invoke_task_save("Updated Task".into(), "Desc".into(), "".into(), "".into());
        {
            // Direct regression guard: closing backdrop while AppState is mutably borrowed must not panic.
            let _s = state.borrow_mut();
            ui.invoke_modal_backdrop_clear();
        }
        assert!(!ui.get_any_modal_open());

        // Re-open task modal and close via X (notes-close-inspector)
        {
            let mut s = state.borrow_mut();
            s.inspector_kind = 1;
            sync_inspector(&ui, &s);
            ui.invoke_modal_backdrop_requested();
        }
        ui.invoke_notes_close_inspector();
        {
            let _s = state.borrow_mut();
            ui.invoke_modal_backdrop_clear();
        }
        assert!(!ui.get_any_modal_open());

        // Note/sticky modal: Save + Close while AppState is mutably borrowed
        let nid = {
            let s = state.borrow();
            s.library.notes.first().map(|n| n.id.clone()).expect("seeded note")
        };
        {
            let mut s = state.borrow_mut();
            s.active_note_id = Some(nid);
            s.inspector_kind = 2;
            sync_inspector(&ui, &s);
            ui.invoke_modal_backdrop_requested();
        }
        assert!(ui.get_any_modal_open());
        ui.invoke_note_save("Updated Note".into(), "Body".into(), 2);
        ui.invoke_modal_backdrop_clear();
        assert!(!ui.get_any_modal_open());

        // Stale blur result after modal closes must be ignored
        ui.set_shortcuts_modal_open(true);
        ui.invoke_modal_backdrop_requested();
        let open_id = backdrop_req_id.load(Ordering::Acquire);
        ui.set_shortcuts_modal_open(false);
        ui.invoke_modal_backdrop_clear();
        let cleared_id = backdrop_req_id.load(Ordering::Acquire);
        assert_ne!(open_id, cleared_id, "closing modal must invalidate backdrop_req_id");
        let sample = artefact::RenderedImage { width: 4, height: 4, rgba: vec![200u8; 4 * 4 * 4] };
        handle_worker_event(
            &ui_weak,
            &state,
            &engine,
            &worker,
            &req_counter,
            &backdrop_req_id,
            WorkerEvent::ModalBackdropReady { image: sample.clone(), request_id: open_id },
        );
        assert!(!ui.get_modal_backdrop_ready(), "stale blur must be ignored");

        // Fresh blur result while modal is open must apply, then clear on close
        ui.set_shortcuts_modal_open(true);
        ui.invoke_modal_backdrop_requested();
        let live_id = backdrop_req_id.load(Ordering::Acquire);
        assert_ne!(cleared_id, live_id, "re-opening modal must advance backdrop_req_id");
        handle_worker_event(
            &ui_weak,
            &state,
            &engine,
            &worker,
            &req_counter,
            &backdrop_req_id,
            WorkerEvent::ModalBackdropReady { image: sample, request_id: live_id },
        );
        assert!(ui.get_modal_backdrop_ready(), "fresh blur must apply while open");
        ui.set_shortcuts_modal_open(false);
        ui.invoke_modal_backdrop_clear();
        assert!(!ui.get_modal_backdrop_ready(), "backdrop must clear on close");

        worker.send(WorkerJob::Shutdown);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn engine_opens_all_supported_formats() {
        let tmp = make_temp_dir("formats");
        let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let pdf = manifest_dir.join("../mobile/tests/data/highlights-evince.pdf");
        let xlsx = manifest_dir.join("../mobile/tests/data/charts.xlsx");
        let docx = tmp.join("sample.docx");
        let pptx = tmp.join("sample.pptx");
        let md = tmp.join("sample.md");
        let txt = tmp.join("sample.txt");
        let csv = tmp.join("sample.csv");

        make_minimal_docx(&docx);
        make_minimal_pptx(&pptx);
        std::fs::write(&md, "# Heading\n\n- Bullet item\n\nBody text.\n").expect("write md");
        std::fs::write(&txt, "Plain text line 1\nPlain text line 2\n").expect("write txt");
        std::fs::write(&csv, "Name,Score\nAda,98\nBob,91\n").expect("write csv");

        let engine = EngineBridge::new();
        let cases = [
            ("pdf", pdf, DocumentKind::Pdf),
            ("docx", docx, DocumentKind::Word),
            ("xlsx", xlsx, DocumentKind::Sheets),
            ("pptx", pptx, DocumentKind::Slides),
            ("md", md.clone(), DocumentKind::Word),
            ("txt", txt.clone(), DocumentKind::Word),
            ("csv", csv, DocumentKind::Sheets),
        ];

        for (ext, path, expected_kind) in cases {
            let path_str = path.to_string_lossy().into_owned();
            let info = engine.open(&path_str, None).unwrap_or_else(|e| panic!("failed to open {ext} ({path_str}): {e}"));
            assert_eq!(info.kind, expected_kind, "unexpected kind for {ext}");
            assert!(!info.pages.is_empty(), "{ext} reported 0 pages");
            let _ = engine.close(info.id, true);
        }

        assert!(render_util::render_text_thumbnail(&md.to_string_lossy(), 240).is_some());
        assert!(render_util::render_text_thumbnail(&txt.to_string_lossy(), 240).is_some());
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn worker_blur_handles_valid_and_invalid_dimensions() {
        let valid = artefact::RenderedImage { width: 32, height: 24, rgba: vec![120u8; 32 * 24 * 4] };
        let out = worker::blur_rgba_downsampled(&valid, 4, 3);
        assert_eq!(out.width, 8);
        assert_eq!(out.height, 6);
        assert_eq!(out.rgba.len(), 8 * 6 * 4);

        let empty = artefact::RenderedImage { width: 0, height: 0, rgba: Vec::new() };
        let out_empty = worker::blur_rgba_downsampled(&empty, 4, 3);
        assert_eq!(out_empty.width, 1);

        let huge = artefact::RenderedImage { width: u32::MAX, height: u32::MAX, rgba: vec![0u8; 4] };
        let out_huge = worker::blur_rgba_downsampled(&huge, 4, 3);
        assert_eq!(out_huge.width, 1);
    }

    #[test]
    fn settings_json_roundtrip_and_defaults() {
        let custom = AppSettings {
            theme: ThemeChoice::Dark,
            clean_appearance: true,
            glass_intensity: 1,
            reduce_motion: true,
            ui_scale_pct: 115,
            toolbar_labels: false,
            system_font: true,
            default_zoom_pct: 125,
            default_highlight_color_idx: 5,
            confirm_unsaved_close: false,
            remember_last_page: false,
            recents_limit: 20,
            ..AppSettings::default()
        };
        let json = serde_json::to_string_pretty(&custom).expect("serialize settings");
        let parsed: AppSettings = serde_json::from_str(&json).expect("deserialize settings");
        assert_eq!(parsed.theme, ThemeChoice::Dark);
        assert!(parsed.clean_appearance);
        assert_eq!(parsed.glass_intensity, 1);
        assert!(parsed.reduce_motion);
        assert_eq!(parsed.ui_scale_pct, 115);
        assert!(!parsed.toolbar_labels);
        assert!(parsed.system_font);
        assert_eq!(parsed.default_zoom_pct, 125);
        assert_eq!(parsed.default_highlight_color_idx, 5);
        assert!(!parsed.confirm_unsaved_close);
        assert!(!parsed.remember_last_page);
        assert_eq!(parsed.recents_limit, 20);

        // Legacy settings.json missing new keys must deserialize cleanly with defaults
        let legacy: AppSettings = serde_json::from_str(r#"{"theme":"light"}"#).expect("legacy json");
        assert_eq!(legacy.glass_intensity, 2);
        assert_eq!(legacy.ui_scale_pct, 100);
        assert!(legacy.confirm_unsaved_close);
        assert!(legacy.remember_last_page);
        assert_eq!(legacy.recents_limit, 40);
    }

    fn write_minimal_png(path: &Path) {
        fn push_chunk(out: &mut Vec<u8>, tag: &[u8; 4], data: &[u8]) {
            out.extend_from_slice(&(data.len() as u32).to_be_bytes());
            out.extend_from_slice(tag);
            out.extend_from_slice(data);
            let mut crc_buf = Vec::with_capacity(4 + data.len());
            crc_buf.extend_from_slice(tag);
            crc_buf.extend_from_slice(data);
            out.extend_from_slice(&crc32(&crc_buf).to_be_bytes());
        }
        fn adler32(bytes: &[u8]) -> u32 {
            let (mut s1, mut s2) = (1u32, 0u32);
            for &b in bytes {
                s1 = (s1 + u32::from(b)) % 65521;
                s2 = (s2 + s1) % 65521;
            }
            (s2 << 16) | s1
        }
        let mut png = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
        let mut ihdr = Vec::with_capacity(13);
        ihdr.extend_from_slice(&4u32.to_be_bytes());
        ihdr.extend_from_slice(&4u32.to_be_bytes());
        ihdr.extend_from_slice(&[8, 2, 0, 0, 0]); // 8-bit RGB
        push_chunk(&mut png, b"IHDR", &ihdr);

        let mut raw = Vec::with_capacity(4 * 13);
        for y in 0..4u8 {
            raw.push(0); // filter: none
            for x in 0..4u8 {
                raw.extend_from_slice(&[80 + x * 40, 120 + y * 25, 220]);
            }
        }
        let len = raw.len() as u16;
        let mut zlib = vec![0x78, 0x01, 0x01];
        zlib.extend_from_slice(&len.to_le_bytes());
        zlib.extend_from_slice(&(!len).to_le_bytes());
        zlib.extend_from_slice(&raw);
        zlib.extend_from_slice(&adler32(&raw).to_be_bytes());
        push_chunk(&mut png, b"IDAT", &zlib);
        push_chunk(&mut png, b"IEND", &[]);
        std::fs::write(path, png).expect("write minimal png");
    }

    #[test]
    fn engine_runs_all_seven_tools() {
        let tmp = make_temp_dir("tools");
        let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let sample_pdf = manifest_dir.join("../mobile/tests/data/highlights-evince.pdf");
        let sample_pdf_str = sample_pdf.to_string_lossy().into_owned();
        let sample_docx = tmp.join("sample.docx");
        let sample_png = tmp.join("sample.png");
        make_minimal_docx(&sample_docx);
        write_minimal_png(&sample_png);

        let engine = EngineBridge::new();
        let base_info = engine.open(&sample_pdf_str, None).expect("open sample pdf");
        let base_pages = base_info.pages.len();
        let _ = engine.close(base_info.id, true);

        let base_opts = |kind, paths| worker::ToolRunOptions {
            kind,
            paths,
            split_every: 1,
            image_dpi: Some(72.0),
            open_password: String::new(),
            owner_password: String::new(),
            page_spec: "all".into(),
            rotate_deg: 90,
            rotate_extract_mode: 0,
        };

        // 1. Merge PDFs
        let merged = tmp.join("merged.pdf");
        let merged_str = merged.to_string_lossy().into_owned();
        worker::run_tool_job(&engine, &base_opts(worker::ToolKind::MergePdfs, vec![sample_pdf_str.clone(), sample_pdf_str.clone()]), &merged_str)
            .expect("merge pdfs");
        let m_info = engine.open(&merged_str, None).expect("open merged pdf");
        assert_eq!(m_info.pages.len(), base_pages * 2);
        let _ = engine.close(m_info.id, true);

        // 2. Split PDF
        let split_dir = tmp.join("split");
        std::fs::create_dir_all(&split_dir).expect("create split dir");
        worker::run_tool_job(&engine, &base_opts(worker::ToolKind::SplitPdf, vec![merged_str.clone()]), &split_dir.to_string_lossy())
            .expect("split pdf");
        let split_count = std::fs::read_dir(&split_dir)
            .expect("read split dir")
            .filter_map(Result::ok)
            .filter(|e| e.path().extension().and_then(|x| x.to_str()) == Some("pdf"))
            .count();
        assert!(split_count >= 2, "expected >=2 split PDFs, got {split_count}");

        // 3. Images to PDF
        let from_img = tmp.join("from_img.pdf");
        let from_img_str = from_img.to_string_lossy().into_owned();
        worker::run_tool_job(&engine, &base_opts(worker::ToolKind::ImagesToPdf, vec![sample_png.to_string_lossy().into_owned()]), &from_img_str)
            .expect("images to pdf");
        let i_info = engine.open(&from_img_str, None).expect("open image pdf");
        assert_eq!(i_info.pages.len(), 1);
        let _ = engine.close(i_info.id, true);

        // 4. Export Office to PDF (.docx)
        let from_docx = tmp.join("from_docx.pdf");
        let from_docx_str = from_docx.to_string_lossy().into_owned();
        worker::run_tool_job(&engine, &base_opts(worker::ToolKind::OfficeToPdf, vec![sample_docx.to_string_lossy().into_owned()]), &from_docx_str)
            .expect("office to pdf");
        let d_info = engine.open(&from_docx_str, None).expect("open docx pdf");
        assert!(!d_info.pages.is_empty());
        let _ = engine.close(d_info.id, true);

        // 5. Protect PDF (single open password, AES-256)
        let protected = tmp.join("protected.pdf");
        let protected_str = protected.to_string_lossy().into_owned();
        let mut prot_opts = base_opts(worker::ToolKind::ProtectPdf, vec![sample_pdf_str.clone()]);
        prot_opts.open_password = "open-pw".into();
        worker::run_tool_job(&engine, &prot_opts, &protected_str).expect("protect pdf");
        assert!(engine.open(&protected_str, None).is_err(), "protected pdf must require password");
        assert_eq!(engine.probe_unlock(&protected_str, Some("wrong-pw"), None), Err(engine_bridge::UnlockError::WrongPassword));
        assert_eq!(engine.probe_unlock(&protected_str, Some("open-pw"), None), Ok(()));
        let p_info = engine.open(&protected_str, Some("open-pw")).expect("open protected pdf with password");
        let _ = engine.close(p_info.id, true);

        // 6. Unlock PDF (single open password)
        let unlocked = tmp.join("unlocked.pdf");
        let unlocked_str = unlocked.to_string_lossy().into_owned();
        let mut unlock_opts = base_opts(worker::ToolKind::UnlockPdf, vec![protected_str]);
        unlock_opts.open_password = "open-pw".into();
        worker::run_tool_job(&engine, &unlock_opts, &unlocked_str).expect("unlock pdf");
        let u_info = engine.open(&unlocked_str, None).expect("open unlocked pdf without password");
        let _ = engine.close(u_info.id, true);

        // 6b. Unlock PDF with separate owner password and restrictions
        let owner_protected = tmp.join("owner_protected.pdf");
        let owner_protected_str = owner_protected.to_string_lossy().into_owned();
        let o_info = engine.open(&sample_pdf_str, None).expect("open sample pdf for owner test");
        engine
            .execute(
                "doc_protect",
                serde_json::json!({
                    "doc": o_info.id,
                    "open_password": "user-pw",
                    "permissions_password": "owner-pw",
                    "copy": false,
                    "compatibility": "aes-256",
                }),
            )
            .expect("protect pdf with owner password");
        engine.save_pdf(o_info.id, Some(&owner_protected_str)).expect("save owner-protected pdf");
        let _ = engine.close(o_info.id, true);
        assert_eq!(engine.probe_unlock(&owner_protected_str, Some("wrong-pw"), None), Err(engine_bridge::UnlockError::WrongPassword));
        assert_eq!(engine.probe_unlock(&owner_protected_str, Some("user-pw"), None), Err(engine_bridge::UnlockError::NeedsOwnerPassword));
        assert_eq!(
            engine.probe_unlock(&owner_protected_str, Some("user-pw"), Some("bad-owner")),
            Err(engine_bridge::UnlockError::WrongOwnerPassword)
        );
        assert_eq!(engine.probe_unlock(&owner_protected_str, Some("user-pw"), Some("owner-pw")), Ok(()));
        let owner_unlocked = tmp.join("owner_unlocked.pdf");
        let owner_unlocked_str = owner_unlocked.to_string_lossy().into_owned();
        let mut owner_unlock_opts = base_opts(worker::ToolKind::UnlockPdf, vec![owner_protected_str]);
        owner_unlock_opts.open_password = "user-pw".into();
        owner_unlock_opts.owner_password = "owner-pw".into();
        worker::run_tool_job(&engine, &owner_unlock_opts, &owner_unlocked_str).expect("unlock owner-protected pdf");
        let ou_info = engine.open(&owner_unlocked_str, None).expect("open owner-unlocked pdf without password");
        let _ = engine.close(ou_info.id, true);

        // 7. Rotate / Extract PDF
        let rotex = tmp.join("rotex.pdf");
        let rotex_str = rotex.to_string_lossy().into_owned();
        let mut rot_opts = base_opts(worker::ToolKind::RotateExtractPdf, vec![merged_str]);
        rot_opts.page_spec = "1".into();
        rot_opts.rotate_deg = 90;
        rot_opts.rotate_extract_mode = 2; // rotate & extract
        worker::run_tool_job(&engine, &rot_opts, &rotex_str).expect("rotate & extract pdf");
        let r_info = engine.open(&rotex_str, None).expect("open rotated extracted pdf");
        assert_eq!(r_info.pages.len(), 1);
        let _ = engine.close(r_info.id, true);

        // Page range parser edge cases
        assert_eq!(engine_bridge::parse_page_range("", 5).expect("empty"), vec![1, 2, 3, 4, 5]);
        assert_eq!(engine_bridge::parse_page_range("1, 3-4", 5).expect("range"), vec![1, 3, 4]);
        assert!(engine_bridge::parse_page_range("0", 5).is_err());
        assert!(engine_bridge::parse_page_range("9", 5).is_err());
        assert!(engine_bridge::parse_page_range("4-2", 5).is_err());
        assert!(engine_bridge::parse_page_range("abc", 5).is_err());

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
