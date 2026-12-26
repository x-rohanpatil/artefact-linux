//! Native `.pptx` editing session backed by `deckcraft_pptx` + `deckcraft_render`
//! with `Arc`-backed Undo/Redo snapshots so slides can be highlighted, underlined,
//! struck through, duplicated, added, deleted, drag-reordered, visually rotated,
//! exported to PDF, and saved back to `.pptx` without modifying upstream crates.

use std::sync::{Arc, Once};

use artefact::{PageInfo, RenderedImage};
use deckcraft_model::text::Strike;
use deckcraft_model::{ColorRef, PhType, Presentation, Rgba, Shape, ShapeKind, Slide, SlideId, TextBody};
use deckcraft_render::RenderOpts;

const MAX_UNDO_STEPS: usize = 40;
const RENDER_THREADS: u16 = 2;

/// Registers Artefact's bundled font faces in DeckCraft's font database once.
pub fn ensure_fonts() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let db = deckcraft_fonts::FontDb::global();
        for bytes in wordcraft_fonts::bundled() {
            db.add_font(bytes.to_vec());
        }
    });
}

#[derive(Clone)]
struct DeckSnapshot {
    pres: Arc<Presentation>,
    rotations: Vec<i32>,
}

#[derive(Clone)]
pub struct DeckSession {
    pres: Arc<Presentation>,
    rotations: Vec<i32>,
    undo_stack: Vec<DeckSnapshot>,
    redo_stack: Vec<DeckSnapshot>,
    pub path: String,
    pub dirty: bool,
}

impl DeckSession {
    pub fn open(path: &str, password: Option<&str>) -> Result<Self, String> {
        let bytes = std::fs::read(path).map_err(|e| format!("Could not read presentation: {e}"))?;
        let pres = if deckcraft_pptx::is_encrypted(&bytes) {
            let pw = password.ok_or_else(|| "Presentation is password protected".to_string())?;
            let package = gridcraft_xlsx::decrypt(&bytes, pw)
                .map_err(|e| format!("Could not decrypt presentation: {e}"))?;
            deckcraft_pptx::import(&package).map_err(|e| format!("Could not open .pptx: {e}"))?
        } else {
            deckcraft_pptx::import(&bytes).map_err(|e| format!("Could not open .pptx: {e}"))?
        };
        ensure_fonts();
        let n = pres.slides.len();
        Ok(Self {
            pres: Arc::new(pres),
            rotations: vec![0; n],
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            path: path.to_string(),
            dirty: false,
        })
    }

    pub fn pres(&self) -> Arc<Presentation> {
        Arc::clone(&self.pres)
    }

    pub fn slide_count(&self) -> usize {
        self.pres.slides.len()
    }

    pub fn rotation_of(&self, idx: usize) -> i32 {
        self.rotations.get(idx).copied().unwrap_or(0).rem_euclid(360)
    }

    pub fn can_undo(&self) -> bool {
        !self.undo_stack.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty()
    }

    pub fn undo_label(&self) -> Option<String> {
        self.can_undo().then(|| "Undo".to_string())
    }

    pub fn redo_label(&self) -> Option<String> {
        self.can_redo().then(|| "Redo".to_string())
    }

    pub fn page_infos(&self) -> Vec<PageInfo> {
        let (w, h) = (self.pres.slide_size.width as f32, self.pres.slide_size.height as f32);
        (0..self.pres.slides.len())
            .map(|i| {
                let rot = self.rotation_of(i);
                let (pw, ph) = if rot == 90 || rot == 270 { (h, w) } else { (w, h) };
                PageInfo {
                    width: pw,
                    height: ph,
                    label: (i + 1).to_string(),
                    rotation: rot as u16,
                }
            })
            .collect()
    }

    fn push_undo(&mut self) {
        if self.undo_stack.len() >= MAX_UNDO_STEPS {
            self.undo_stack.remove(0);
        }
        self.undo_stack.push(DeckSnapshot {
            pres: Arc::clone(&self.pres),
            rotations: self.rotations.clone(),
        });
        self.redo_stack.clear();
        self.dirty = true;
    }

    pub fn undo(&mut self) -> bool {
        let Some(prev) = self.undo_stack.pop() else {
            return false;
        };
        self.redo_stack.push(DeckSnapshot {
            pres: Arc::clone(&self.pres),
            rotations: self.rotations.clone(),
        });
        self.pres = prev.pres;
        self.rotations = prev.rotations;
        self.dirty = !self.undo_stack.is_empty();
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(next) = self.redo_stack.pop() else {
            return false;
        };
        self.undo_stack.push(DeckSnapshot {
            pres: Arc::clone(&self.pres),
            rotations: self.rotations.clone(),
        });
        self.pres = next.pres;
        self.rotations = next.rotations;
        self.dirty = true;
        true
    }

    pub fn duplicate_slide(&mut self, idx: usize) -> Result<usize, String> {
        if idx >= self.pres.slides.len() {
            return Err("Slide index out of range".into());
        }
        self.push_undo();
        let rot = self.rotation_of(idx);
        let pres = Arc::make_mut(&mut self.pres);
        let new_id = SlideId(pres.alloc_id().ok_or_else(|| "Presentation id limit reached".to_string())?);
        let Some(src_slide) = pres.slides.get(idx) else {
            return Err("Slide index out of range".into());
        };
        let mut cloned = (**src_slide).clone();
        cloned.id = new_id;
        let insert_at = idx + 1;
        pres.slides.insert(insert_at, Arc::new(cloned));
        self.rotations.insert(insert_at, rot);
        Ok(insert_at)
    }

    pub fn add_blank_slide(&mut self, after_idx: usize) -> Result<usize, String> {
        self.push_undo();
        let pres = Arc::make_mut(&mut self.pres);
        let new_id = SlideId(pres.alloc_id().ok_or_else(|| "Presentation id limit reached".to_string())?);
        // Prefer a blank layout; fall back to the active slide's layout or first master layout.
        let layout_id = pres
            .masters
            .iter()
            .flat_map(|m| m.layouts.iter())
            .find(|l| l.name.to_ascii_lowercase().contains("blank"))
            .map(|l| l.id)
            .or_else(|| pres.slides.get(after_idx).map(|s| s.layout))
            .or_else(|| pres.masters.first().and_then(|m| m.layouts.first().map(|l| l.id)))
            .unwrap_or_default();
        let slide = Slide {
            id: new_id,
            layout: layout_id,
            ..Slide::default()
        };
        let insert_at = (after_idx + 1).min(pres.slides.len());
        pres.slides.insert(insert_at, Arc::new(slide));
        self.rotations.insert(insert_at, 0);
        Ok(insert_at)
    }

    pub fn delete_slides(&mut self, indices_0based: &[usize]) -> Result<(), String> {
        let total = self.pres.slides.len();
        let mut uniq: Vec<usize> = indices_0based
            .iter()
            .copied()
            .filter(|&i| i < total)
            .collect();
        uniq.sort_unstable();
        uniq.dedup();
        if uniq.is_empty() {
            return Err("No valid slides selected".into());
        }
        if uniq.len() >= total {
            return Err("Cannot delete the last remaining slide".into());
        }
        self.push_undo();
        let pres = Arc::make_mut(&mut self.pres);
        for idx in uniq.into_iter().rev() {
            pres.slides.remove(idx);
            if idx < self.rotations.len() {
                self.rotations.remove(idx);
            }
        }
        Ok(())
    }

    pub fn drag_move_slide(&mut self, from: usize, to: usize) -> Result<(), String> {
        let total = self.pres.slides.len();
        if from >= total || to >= total {
            return Err("Slide index out of range".into());
        }
        if from == to {
            return Ok(());
        }
        self.push_undo();
        let pres = Arc::make_mut(&mut self.pres);
        let slide = pres.slides.remove(from);
        pres.slides.insert(to, slide);
        if from < self.rotations.len() {
            let rot = self.rotations.remove(from);
            let dst = to.min(self.rotations.len());
            self.rotations.insert(dst, rot);
        }
        Ok(())
    }

    pub fn move_slides(&mut self, selected_0based: &[usize], insert_pos: usize) -> Result<Vec<usize>, String> {
        let total = self.pres.slides.len();
        let mut sel: Vec<usize> = selected_0based
            .iter()
            .copied()
            .filter(|&i| i < total)
            .collect();
        sel.sort_unstable();
        sel.dedup();
        if sel.is_empty() || total <= 1 {
            return Ok(sel);
        }
        self.push_undo();
        let pres = Arc::make_mut(&mut self.pres);
        let mut remaining_slides = Vec::with_capacity(total - sel.len());
        let mut moving_slides = Vec::with_capacity(sel.len());
        let mut remaining_rots = Vec::with_capacity(total - sel.len());
        let mut moving_rots = Vec::with_capacity(sel.len());
        for i in 0..total {
            let Some(sl) = pres.slides.get(i).cloned() else {
                continue;
            };
            let rt = self.rotations.get(i).copied().unwrap_or(0);
            if sel.binary_search(&i).is_ok() {
                moving_slides.push(sl);
                moving_rots.push(rt);
            } else {
                remaining_slides.push(sl);
                remaining_rots.push(rt);
            }
        }
        let pos = insert_pos.min(remaining_slides.len());
        let new_indices: Vec<usize> = (pos..pos + moving_slides.len()).collect();
        let mut out_slides = Vec::with_capacity(total);
        let mut out_rots = Vec::with_capacity(total);
        out_slides.extend_from_slice(&remaining_slides[..pos]);
        out_slides.extend(moving_slides);
        out_slides.extend_from_slice(&remaining_slides[pos..]);
        out_rots.extend_from_slice(&remaining_rots[..pos]);
        out_rots.extend(moving_rots);
        out_rots.extend_from_slice(&remaining_rots[pos..]);
        pres.slides = out_slides;
        self.rotations = out_rots;
        Ok(new_indices)
    }

    pub fn rotate_slides(&mut self, indices_0based: &[usize], delta_deg: i32) {
        let total = self.pres.slides.len();
        let valid: Vec<usize> = indices_0based
            .iter()
            .copied()
            .filter(|&i| i < total)
            .collect();
        if valid.is_empty() {
            return;
        }
        self.push_undo();
        if self.rotations.len() < total {
            self.rotations.resize(total, 0);
        }
        for i in valid {
            if let Some(rot) = self.rotations.get_mut(i) {
                *rot = (*rot + delta_deg).rem_euclid(360);
            }
        }
    }

    /// Applies Highlight (all 6 pastel colors), Underline, or Strikethrough to text shapes
    /// on `slide_idx` overlapping `sel_rects` (or containing `sel_text`).
    pub fn markup_slide_selection(
        &mut self,
        slide_idx: usize,
        sel_rects: &[[f32; 4]],
        sel_text: &str,
        kind: &str,
        color_rgb: Option<(u8, u8, u8)>,
    ) -> Result<usize, String> {
        if slide_idx >= self.pres.slides.len() {
            return Err("Slide index out of range".into());
        }
        let rot = self.rotation_of(slide_idx);
        let (sw, sh) = (self.pres.slide_size.width as f32, self.pres.slide_size.height as f32);
        // Un-rotate viewer selection rectangles back into unrotated slide points.
        let unrot_rects: Vec<[f32; 4]> = sel_rects
            .iter()
            .map(|r| unrotate_rect(*r, sw, sh, rot))
            .collect();

        // Collect normalized text snippets and matching PlacedShape ids overlapping selection.
        let placed = deckcraft_render::place_slide(&self.pres, slide_idx);
        let mut target_shape_ids = std::collections::HashSet::new();
        for ps in &placed.shapes {
            if ps.is_group {
                continue;
            }
            let pr = [ps.rect.x0 as f32, ps.rect.y0 as f32, ps.rect.x1 as f32, ps.rect.y1 as f32];
            if unrot_rects.iter().any(|sr| rects_overlap(*sr, pr)) {
                target_shape_ids.insert(ps.id);
            }
        }

        let needle = normalize_ws(sel_text);
        self.push_undo();
        let pres = Arc::make_mut(&mut self.pres);
        let Some(slide_arc) = pres.slides.get_mut(slide_idx) else {
            return Err("Slide index out of range".into());
        };
        let slide = Arc::make_mut(slide_arc);
        let mut touched = 0usize;

        for shape in &mut slide.shapes {
            touched += apply_markup_to_shape(shape, &target_shape_ids, &needle, kind, color_rgb);
        }

        if touched == 0 {
            // Undo the empty snapshot so Undo stack stays clean when nothing matched.
            let _ = self.undo();
            return Err("Select text inside an editable slide text box first".into());
        }
        Ok(touched)
    }

    pub fn save(&mut self, path: &str) -> Result<(), String> {
        let bytes = deckcraft_pptx::export(&self.pres)
            .map_err(|e| format!("Failed to export .pptx: {e}"))?;
        std::fs::write(path, bytes).map_err(|e| format!("Failed to write {path}: {e}"))?;
        self.path = path.to_string();
        self.dirty = false;
        Ok(())
    }

    pub fn export_pdf(&self, path: &str) -> Result<(), String> {
        let bytes = deckcraft_pdf::export(&self.pres, &deckcraft_pdf::PdfOptions::default())
            .map_err(|e| format!("Failed to export PDF: {e}"))?;
        std::fs::write(path, bytes).map_err(|e| format!("Failed to write {path}: {e}"))?;
        Ok(())
    }

    pub fn slide_title(&self, idx: usize) -> String {
        self.pres
            .slides
            .get(idx)
            .and_then(|sl| {
                sl.shapes
                    .iter()
                    .find(|s| s.ph_type().is_some_and(PhType::is_title))
                    .and_then(|s| s.text.as_ref())
                    .map(|t| t.text().trim().to_string())
            })
            .unwrap_or_default()
    }
}

/// Renders slide `page` of `pres` at `scale`, applying visual `rot_deg` (0/90/180/270).
pub fn render_slide_rotated(
    pres: &Presentation,
    page: u32,
    scale: f32,
    rot_deg: i32,
) -> Result<RenderedImage, String> {
    ensure_fonts();
    let idx = page as usize;
    if idx >= pres.slides.len() {
        return Err(format!("Slide {} is out of range", page + 1));
    }
    let opts = RenderOpts {
        scale: f64::from(scale.clamp(0.15, 7.5)),
        threads: RENDER_THREADS,
        ..RenderOpts::default()
    };
    let img = deckcraft_render::render_slide(pres, idx, &opts);
    if img.width == 0 || img.height == 0 {
        return Err(format!("Slide {} could not be drawn", page + 1));
    }
    Ok(rotate_rgba(
        RenderedImage {
            width: img.width,
            height: img.height,
            rgba: img.pixels,
        },
        rot_deg,
    ))
}

fn rotate_rgba(src: RenderedImage, rot_deg: i32) -> RenderedImage {
    let rot = rot_deg.rem_euclid(360);
    if rot == 0 {
        return src;
    }
    let w = src.width as usize;
    let h = src.height as usize;
    let (dw, dh) = if rot == 90 || rot == 270 { (h, w) } else { (w, h) };
    let mut dst = vec![0u8; dw * dh * 4];
    for y in 0..h {
        for x in 0..w {
            let (dx, dy) = match rot {
                90 => (h - 1 - y, x),
                180 => (w - 1 - x, h - 1 - y),
                270 => (y, w - 1 - x),
                _ => (x, y),
            };
            let si = (y * w + x) * 4;
            let di = (dy * dw + dx) * 4;
            dst[di..di + 4].copy_from_slice(&src.rgba[si..si + 4]);
        }
    }
    RenderedImage {
        width: dw as u32,
        height: dh as u32,
        rgba: dst,
    }
}

fn unrotate_rect(r: [f32; 4], sw: f32, sh: f32, rot_deg: i32) -> [f32; 4] {
    let rot = rot_deg.rem_euclid(360);
    let map_pt = |x: f32, y: f32| match rot {
        90 => (y, sh - x),
        180 => (sw - x, sh - y),
        270 => (sw - y, x),
        _ => (x, y),
    };
    let (x0, y0) = map_pt(r[0], r[1]);
    let (x1, y1) = map_pt(r[2], r[3]);
    [x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1)]
}

fn rects_overlap(a: [f32; 4], b: [f32; 4]) -> bool {
    a[0] <= b[2] + 2.0 && a[2] >= b[0] - 2.0 && a[1] <= b[3] + 2.0 && a[3] >= b[1] - 2.0
}

fn normalize_ws(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ").to_ascii_lowercase()
}

fn apply_markup_to_shape(
    shape: &mut Shape,
    target_ids: &std::collections::HashSet<deckcraft_model::ShapeId>,
    needle: &str,
    kind: &str,
    color_rgb: Option<(u8, u8, u8)>,
) -> usize {
    let mut touched = 0usize;
    let is_target = target_ids.contains(&shape.id);

    if let Some(body) = shape.text.as_mut() {
        touched += apply_markup_to_body(body, is_target, needle, kind, color_rgb);
    }

    match &mut shape.kind {
        ShapeKind::Group { children, .. } => {
            for child in children.iter_mut() {
                touched += apply_markup_to_shape(child, target_ids, needle, kind, color_rgb);
            }
        }
        ShapeKind::Table(table) => {
            for row in &mut table.rows {
                for cell in &mut row.cells {
                    touched += apply_markup_to_body(&mut cell.text, is_target, needle, kind, color_rgb);
                }
            }
        }
        _ => {}
    }

    touched
}

fn apply_markup_to_body(
    body: &mut TextBody,
    is_target: bool,
    needle: &str,
    kind: &str,
    color_rgb: Option<(u8, u8, u8)>,
) -> usize {
    let mut touched = 0usize;
    let has_needle = !needle.is_empty();
    for para in &mut body.paragraphs {
        let para_norm = normalize_ws(
            &para.runs.iter().map(|r| r.text.as_str()).collect::<String>(),
        );
        let para_matches_text = has_needle && !para_norm.is_empty() && (para_norm.contains(needle) || needle.contains(&para_norm));
        if !(is_target || para_matches_text) {
            continue;
        }
        for run in &mut para.runs {
            if run.text.is_empty() {
                continue;
            }
            let run_norm = normalize_ws(&run.text);
            let run_ok = !has_needle
                || run_norm.is_empty()
                || run_norm.contains(needle)
                || needle.contains(&run_norm)
                || para_matches_text;
            if !run_ok {
                continue;
            }
            match kind {
                "underline" => {
                    run.props.underline = Some("sng".to_string());
                }
                "strikeout" => {
                    run.props.strike = Some(Strike::Single);
                }
                _ => {
                    if let Some((r, g, b)) = color_rgb {
                        run.props.highlight = Some(ColorRef::rgb(Rgba { r, g, b, a: 0x94 }));
                    }
                }
            }
            touched += 1;
        }
    }
    touched
}
