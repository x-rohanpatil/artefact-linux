//! Virtualized multi-page layout, zoom-bucket LRU cache, and DPI scaling helpers
//! for the continuous vertical & horizontal document reader viewport.

use std::collections::{HashMap, HashSet};

use artefact::PageInfo;
use slint::Image;

pub const MIN_ZOOM_PCT: i32 = 25;
pub const MAX_ZOOM_PCT: i32 = 400;
pub const PAGE_GAP: f32 = 14.0;
pub const MAX_RASTER_DIM: f32 = 3600.0;
pub const CACHE_BUDGET_BYTES: usize = 256 * 1024 * 1024;

/// Snap zoom percentage to clean buckets so small wheel/pinch nudges reuse cached renders.
pub fn zoom_bucket(zoom_pct: i32) -> i32 {
    let z = zoom_pct.clamp(MIN_ZOOM_PCT, MAX_ZOOM_PCT);
    if z <= 150 {
        (((z as f32 / 25.0).round() as i32) * 25).clamp(25, 150)
    } else if z <= 300 {
        (((z as f32 / 50.0).round() as i32) * 50).clamp(150, 300)
    } else {
        (((z as f32 / 100.0).round() as i32) * 100).clamp(300, 400)
    }
}

/// Target rasterization scale for a page at a given zoom bucket, capped so the longest
/// rendered edge never exceeds `MAX_RASTER_DIM` (keeping 500% zoom crisp and OOM-safe).
pub fn raster_scale_for_page(bucket: i32, page_w_pt: f32, page_h_pt: f32) -> f32 {
    let desired = (bucket as f32 / 100.0) * 1.5;
    let long_edge = page_w_pt.max(page_h_pt).max(1.0);
    let max_allowed = MAX_RASTER_DIM / long_edge;
    desired.min(max_allowed).clamp(0.25, 7.5)
}

#[derive(Clone, Copy, Debug)]
pub struct PageRect {
    pub index: u32,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

#[derive(Clone, Debug, Default)]
pub struct DocLayout {
    pub content_w: f32,
    pub content_h: f32,
    pub pages: Vec<PageRect>,
}

impl DocLayout {
    pub fn min_x(&self, viewport_w: f32) -> f32 {
        (viewport_w - self.content_w).min(0.0)
    }

    pub fn min_y(&self, viewport_h: f32) -> f32 {
        (viewport_h - self.content_h).min(0.0)
    }

    /// Find the page covering `(cx, cy)` or closest along the active scroll axis.
    pub fn nearest_page(&self, cx: f32, cy: f32, horizontal: bool) -> Option<usize> {
        if self.pages.is_empty() {
            return None;
        }
        let mut best_idx = 0usize;
        let mut best_dist = f32::INFINITY;
        for (i, r) in self.pages.iter().enumerate() {
            let inside_x = cx >= r.x && cx <= r.x + r.w;
            let inside_y = cy >= r.y && cy <= r.y + r.h;
            if inside_x && inside_y {
                return Some(i);
            }
            let dist = if horizontal {
                let mid_x = r.x + r.w * 0.5;
                (cx - mid_x).abs()
            } else {
                let mid_y = r.y + r.h * 0.5;
                (cy - mid_y).abs()
            };
            if dist < best_dist {
                best_dist = dist;
                best_idx = i;
            }
        }
        Some(best_idx)
    }

    /// Return pages intersecting the given content-space rectangle, sorted by distance to center.
    pub fn pages_in_rect(&self, left: f32, top: f32, right: f32, bottom: f32, center_x: f32, center_y: f32) -> Vec<u32> {
        let mut hits: Vec<(f32, u32)> = self
            .pages
            .iter()
            .filter(|r| r.x + r.w >= left && r.x <= right && r.y + r.h >= top && r.y <= bottom)
            .map(|r| {
                let dx = (r.x + r.w * 0.5) - center_x;
                let dy = (r.y + r.h * 0.5) - center_y;
                (dx * dx + dy * dy, r.index)
            })
            .collect();
        hits.sort_by(|a, b| a.0.total_cmp(&b.0));
        hits.into_iter().map(|(_, idx)| idx).collect()
    }
}

/// Lay out all document pages either vertically (continuous stack) or horizontally (side-by-side strip).
pub fn compute_layout(pages: &[PageInfo], zoom_f: f32, horizontal: bool, viewport_w: f32, viewport_h: f32, fullscreen: bool) -> DocLayout {
    if pages.is_empty() {
        return DocLayout { content_w: viewport_w.max(1.0), content_h: viewport_h.max(1.0), pages: Vec::new() };
    }

    let s = (zoom_f / 100.0).max(0.1);
    let pad_x = if fullscreen { 8.0 } else { 16.0 };
    let pad_y = if fullscreen { 8.0 } else { 16.0 };
    let mut rects = Vec::with_capacity(pages.len());

    if horizontal {
        let max_ph = pages.iter().map(|p| p.height.max(100.0) * s).fold(0.0_f32, f32::max);
        let content_h = viewport_h.max(max_ph + pad_y * 2.0);
        let mut cursor_x = pad_x;
        for (i, p) in pages.iter().enumerate() {
            let w = (p.width.max(100.0) * s).max(80.0);
            let h = (p.height.max(100.0) * s).max(80.0);
            let y = (content_h - h) * 0.5;
            rects.push(PageRect { index: i as u32, x: cursor_x, y, w, h });
            cursor_x += w + PAGE_GAP;
        }
        let total_w = (cursor_x - PAGE_GAP + pad_x).max(0.0);
        let content_w = viewport_w.max(total_w);
        // Center the strip horizontally when narrower than the viewport
        if total_w < content_w {
            let shift = (content_w - total_w) * 0.5;
            for r in &mut rects {
                r.x += shift;
            }
        }
        DocLayout { content_w, content_h, pages: rects }
    } else {
        let max_pw = pages.iter().map(|p| p.width.max(100.0) * s).fold(0.0_f32, f32::max);
        let content_w = viewport_w.max(max_pw + pad_x * 2.0);
        let mut cursor_y = pad_y;
        for (i, p) in pages.iter().enumerate() {
            let w = (p.width.max(100.0) * s).max(80.0);
            let h = (p.height.max(100.0) * s).max(80.0);
            let x = (content_w - w) * 0.5;
            rects.push(PageRect { index: i as u32, x, y: cursor_y, w, h });
            cursor_y += h + PAGE_GAP;
        }
        let total_h = (cursor_y - PAGE_GAP + pad_y).max(0.0);
        let content_h = viewport_h.max(total_h);
        DocLayout { content_w, content_h, pages: rects }
    }
}

struct CachedPage {
    image: Image,
    byte_size: usize,
    last_used: u64,
}

#[derive(Default)]
pub struct PageCache {
    entries: HashMap<(u64, u32, i32), CachedPage>,
    stale_keys: HashSet<(u64, u32, i32)>,
    in_flight: HashSet<(u64, u32, i32)>,
    page_texts: HashMap<(u64, u32), String>,
    slide_notes: HashMap<(u64, u32), String>,
    total_bytes: usize,
    tick: u64,
}

impl PageCache {
    pub fn insert(
        &mut self,
        doc_id: u64,
        page: u32,
        bucket: i32,
        image: Image,
        byte_size: usize,
        page_text: String,
        slide_notes: String,
        keep_pages: &[u32],
    ) {
        self.tick += 1;
        let key = (doc_id, page, bucket);
        if let Some(prev) = self.entries.remove(&key) {
            self.total_bytes = self.total_bytes.saturating_sub(prev.byte_size);
        }
        self.total_bytes += byte_size;
        self.entries.insert(key, CachedPage { image, byte_size, last_used: self.tick });
        self.stale_keys.remove(&key);
        if !page_text.is_empty() {
            self.page_texts.insert((doc_id, page), page_text);
        }
        if !slide_notes.is_empty() {
            self.slide_notes.insert((doc_id, page), slide_notes);
        }
        self.evict_if_needed(doc_id, keep_pages, bucket);
    }

    pub fn has_exact(&self, doc_id: u64, page: u32, bucket: i32) -> bool {
        let key = (doc_id, page, bucket);
        self.entries.contains_key(&key) && !self.stale_keys.contains(&key)
    }

    /// Mark cached renders for `doc_id` (optionally limited to one page) as stale so they
    /// re-render in the background while keeping the existing bitmap visible (zero flicker).
    pub fn invalidate_keep_stale(&mut self, doc_id: u64, only_page: Option<u32>) {
        for &key in self.entries.keys() {
            if key.0 == doc_id && only_page.is_none_or(|p| p == key.1) {
                self.stale_keys.insert(key);
            }
        }
        self.in_flight.retain(|&(d, p, _)| !(d == doc_id && only_page.is_none_or(|target| target == p)));
    }

    /// Return the exact rendered page for `target_bucket`, or the closest cached bucket
    /// so the GPU can immediately scale it during fast scrolling and zooming.
    pub fn best_image(&mut self, doc_id: u64, page: u32, target_bucket: i32) -> Option<Image> {
        self.tick += 1;
        let exact_key = (doc_id, page, target_bucket);
        if let Some(entry) = self.entries.get_mut(&exact_key) {
            entry.last_used = self.tick;
            return Some(entry.image.clone());
        }
        let best_key = self.entries.keys().filter(|(d, p, _)| *d == doc_id && *p == page).copied().min_by_key(|&(_, _, b)| {
            let diff = (b - target_bucket).abs();
            // Prefer slightly higher-res over slightly lower-res when equidistant
            let penalty = if b < target_bucket { 1 } else { 0 };
            (diff, penalty)
        })?;
        let entry = self.entries.get_mut(&best_key)?;
        entry.last_used = self.tick;
        Some(entry.image.clone())
    }

    /// Return `(fallback, sharp)` for cross-fading when a sharp exact-bucket render replaces
    /// a lower-resolution (or stale) cached render without flicker.
    pub fn best_image_pair(&mut self, doc_id: u64, page: u32, target_bucket: i32) -> (Option<Image>, Option<Image>) {
        self.tick += 1;
        let exact_key = (doc_id, page, target_bucket);
        let has_fresh_exact = self.entries.contains_key(&exact_key) && !self.stale_keys.contains(&exact_key);
        let fallback_key = self
            .entries
            .keys()
            .filter(|&&(d, p, b)| d == doc_id && p == page && !(has_fresh_exact && b == target_bucket))
            .copied()
            .min_by_key(|&(_, _, b)| {
                let diff = (b - target_bucket).abs();
                let penalty = if b < target_bucket { 1 } else { 0 };
                (diff, penalty)
            });
        let fallback = fallback_key.and_then(|k| {
            let entry = self.entries.get_mut(&k)?;
            entry.last_used = self.tick;
            Some(entry.image.clone())
        });
        let sharp = if has_fresh_exact {
            self.entries.get_mut(&exact_key).map(|entry| {
                entry.last_used = self.tick;
                entry.image.clone()
            })
        } else {
            None
        };
        (fallback, sharp)
    }

    pub fn mark_in_flight(&mut self, doc_id: u64, page: u32, bucket: i32) -> bool {
        self.in_flight.insert((doc_id, page, bucket))
    }

    pub fn finish_in_flight(&mut self, doc_id: u64, page: u32, bucket: i32) {
        self.in_flight.remove(&(doc_id, page, bucket));
    }

    pub fn clear_in_flight(&mut self) {
        self.in_flight.clear();
    }

    pub fn clear_page(&mut self, doc_id: u64, page: u32) {
        let mut removed = 0usize;
        self.entries.retain(|&(d, p, _), v| {
            if d == doc_id && p == page {
                removed += v.byte_size;
                false
            } else {
                true
            }
        });
        self.total_bytes = self.total_bytes.saturating_sub(removed);
        self.stale_keys.retain(|&(d, p, _)| !(d == doc_id && p == page));
        self.in_flight.retain(|&(d, p, _)| !(d == doc_id && p == page));
    }

    pub fn clear_doc(&mut self, doc_id: u64) {
        let mut removed = 0usize;
        self.entries.retain(|&(d, _, _), v| {
            if d == doc_id {
                removed += v.byte_size;
                false
            } else {
                true
            }
        });
        self.total_bytes = self.total_bytes.saturating_sub(removed);
        self.stale_keys.retain(|&(d, _, _)| d != doc_id);
        self.in_flight.retain(|&(d, _, _)| d != doc_id);
        self.page_texts.retain(|&(d, _), _| d != doc_id);
        self.slide_notes.retain(|&(d, _), _| d != doc_id);
    }

    pub fn page_text(&self, doc_id: u64, page: u32) -> Option<&str> {
        self.page_texts.get(&(doc_id, page)).map(String::as_str)
    }

    pub fn set_page_text(&mut self, doc_id: u64, page: u32, text: String) {
        self.page_texts.insert((doc_id, page), text);
    }

    pub fn slide_notes(&self, doc_id: u64, page: u32) -> Option<&str> {
        self.slide_notes.get(&(doc_id, page)).map(String::as_str)
    }

    fn evict_if_needed(&mut self, active_doc: u64, keep_pages: &[u32], keep_bucket: i32) {
        if self.total_bytes <= CACHE_BUDGET_BYTES {
            return;
        }
        // Protect at most one bucket per visible page (preferring `keep_bucket`, else closest)
        // so zooming through multiple buckets never pins all of them in RAM.
        let mut protected: HashSet<(u64, u32, i32)> = HashSet::with_capacity(keep_pages.len());
        for &p in keep_pages {
            let exact = (active_doc, p, keep_bucket);
            if self.entries.contains_key(&exact) {
                protected.insert(exact);
            } else if let Some(best) = self
                .entries
                .keys()
                .filter(|(d, page, _)| *d == active_doc && *page == p)
                .copied()
                .min_by_key(|&(_, _, b)| {
                    let diff = (b - keep_bucket).abs();
                    let penalty = if b < keep_bucket { 1 } else { 0 };
                    (diff, penalty)
                })
            {
                protected.insert(best);
            }
        }
        let mut candidates: Vec<((u64, u32, i32), u64, usize)> = self
            .entries
            .iter()
            .filter(|&(k, _)| !protected.contains(k))
            .map(|(&k, v)| (k, v.last_used, v.byte_size))
            .collect();
        candidates.sort_by_key(|&(_, last_used, _)| last_used);
        for (k, _, size) in candidates {
            if self.total_bytes <= CACHE_BUDGET_BYTES {
                break;
            }
            if self.entries.remove(&k).is_some() {
                self.total_bytes = self.total_bytes.saturating_sub(size);
                self.stale_keys.remove(&k);
            }
        }
    }
}
