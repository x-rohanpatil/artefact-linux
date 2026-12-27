//! Direct Rust bridge over `artefact::MobileSession` — zero UniFFI/FFI serialization overhead.
//!
//! Exposes typed helpers for PDF, Word, Slides, Sheets, Markdown, Photos, and all automation tools.

use std::sync::Arc;

use artefact::{
    CellSpan, CellView, CommentInfo, DocumentInfo, DocumentKind, MobileError, MobileSession,
    OutlineEntry, PhotoEditor, RenderedImage, SearchHit, SheetAxes, SheetInfo, SheetStats,
    TextRange, ToolInfo, WidgetInfo, WordCaret, WordParagraph,
};
use pulldown_cmark::{Event, HeadingLevel, Options, Parser, Tag, TagEnd};
use serde_json::{Value, json};

pub struct EngineBridge {
    pub session: Arc<MobileSession>,
    pub photo: Arc<PhotoEditor>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UnlockError {
    NeedsPassword,
    WrongPassword,
    NeedsOwnerPassword,
    WrongOwnerPassword,
    Other(String),
}

impl std::fmt::Display for UnlockError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NeedsPassword => write!(f, "Enter the password to unlock this PDF."),
            Self::WrongPassword => write!(f, "Incorrect password. Please try again."),
            Self::NeedsOwnerPassword => {
                write!(f, "This file has extra restrictions. Enter its owner password too.")
            }
            Self::WrongOwnerPassword => {
                write!(f, "That owner password is incorrect. Please try again.")
            }
            Self::Other(msg) => write!(f, "{msg}"),
        }
    }
}

fn is_owner_password_error(msg: &str) -> bool {
    let lower = msg.to_ascii_lowercase();
    lower.contains("owner password")
        || lower.contains("permissions password")
        || lower.contains("security settings")
        || lower.contains("don't allow")
}

impl EngineBridge {
    pub fn new() -> Self {
        let session = MobileSession::new();
        session.set_locale(detect_locale());
        let photo = PhotoEditor::new();
        Self { session, photo }
    }

    pub fn version(&self) -> String {
        artefact::engine_version()
    }

    pub fn tools(&self) -> Vec<ToolInfo> {
        self.session.tools()
    }

    pub fn open(&self, path: &str, password: Option<&str>) -> Result<DocumentInfo, MobileError> {
        self.session.open(path.to_string(), password.map(str::to_string))
    }

    pub fn close(&self, doc: u64, discard: bool) -> Result<(), MobileError> {
        self.session.close(doc, discard)
    }

    pub fn document(&self, doc: u64) -> Result<DocumentInfo, MobileError> {
        self.session.document(doc)
    }

    pub fn outline(&self, doc: u64) -> Result<Vec<OutlineEntry>, MobileError> {
        self.session.outline(doc)
    }

    pub fn comments(&self, doc: u64) -> Result<Vec<CommentInfo>, MobileError> {
        self.session.comments(doc)
    }

    pub fn render_page(&self, doc: u64, page: u32, scale: f32) -> Result<RenderedImage, MobileError> {
        self.session.render_page(doc, page, scale.clamp(0.15, 7.5), None)
    }

    pub fn thumbnail(&self, path: &str, max_side: u32) -> Result<RenderedImage, MobileError> {
        artefact::file_thumbnail(path.to_string(), max_side)
    }

    pub fn slide_notes(&self, doc: u64, page: u32) -> Result<String, MobileError> {
        self.session.slide_notes(doc, page)
    }

    pub fn page_text(&self, doc: u64, page: u32) -> Result<String, MobileError> {
        self.session.page_plain_text(doc, page)
    }

    pub fn find_all(
        &self,
        doc: u64,
        page_count: u32,
        query: &str,
        case_sensitive: bool,
        whole_words: bool,
    ) -> Result<Vec<SearchHit>, MobileError> {
        if query.trim().is_empty() {
            return Ok(Vec::new());
        }
        let mut hits = Vec::new();
        for p in 0..page_count {
            if let Ok(mut found) =
                self.session
                    .find_in_page(doc, p, query.to_string(), case_sensitive, whole_words)
            {
                hits.append(&mut found);
                if hits.len() >= 250 {
                    break;
                }
            }
        }
        Ok(hits)
    }

    pub fn word_at(&self, doc: u64, page: u32, x: f32, y: f32) -> Result<Option<String>, MobileError> {
        let Some(range) = self.session.word_at(doc, page, x, y, 8.0)? else {
            return Ok(None);
        };
        self.session.text_of(doc, range).map(Some)
    }

    pub fn text_of(&self, doc: u64, range: TextRange) -> Result<String, MobileError> {
        self.session.text_of(doc, range)
    }

    pub fn nearest_glyph(&self, doc: u64, page: u32, x: f32, y: f32) -> Result<Option<u32>, MobileError> {
        self.session.nearest_glyph(doc, page, x, y)
    }

    pub fn text_rects(&self, doc: u64, range: TextRange) -> Result<Vec<f32>, MobileError> {
        self.session.text_rects(doc, range)
    }

    pub fn widgets(&self, doc: u64) -> Result<Vec<WidgetInfo>, MobileError> {
        self.session.widgets(doc)
    }

    pub fn fill_form(&self, doc: u64, values: Value) -> Result<String, MobileError> {
        self.execute("form_fill", json!({ "doc": doc, "values": values }))
    }

    pub fn execute(&self, name: &str, args: Value) -> Result<String, MobileError> {
        self.session.execute(name.to_string(), args.to_string())
    }

    // ---- PDF Workbench mutations ----

    pub fn save_pdf(&self, doc: u64, path: Option<&str>) -> Result<String, MobileError> {
        let mut args = json!({ "doc": doc });
        if let Some(p) = path {
            args["path"] = Value::String(p.to_string());
        }
        self.execute("doc_save", args)
    }

    pub fn undo(&self, doc: u64, kind: DocumentKind) -> Result<String, MobileError> {
        match kind {
            DocumentKind::Pdf => self.execute("edit_undo", json!({ "doc": doc })),
            DocumentKind::Word => self.session.word_command(doc, "edit.undo".into(), "".into()),
            DocumentKind::Sheets => self.session.sheet_command(
                doc,
                0,
                CellSpan { row0: 0, col0: 0, row1: 0, col1: 0 },
                "edit.undo".into(),
                "".into(),
            ),
            DocumentKind::Slides => Err(MobileError::Command("Slides are read-only".into())),
        }
    }

    pub fn redo(&self, doc: u64, kind: DocumentKind) -> Result<String, MobileError> {
        match kind {
            DocumentKind::Pdf => self.execute("edit_redo", json!({ "doc": doc })),
            DocumentKind::Word => self.session.word_command(doc, "edit.redo".into(), "".into()),
            DocumentKind::Sheets => self.session.sheet_command(
                doc,
                0,
                CellSpan { row0: 0, col0: 0, row1: 0, col1: 0 },
                "edit.redo".into(),
                "".into(),
            ),
            DocumentKind::Slides => Err(MobileError::Command("Slides are read-only".into())),
        }
    }

    pub fn rotate_pages(&self, doc: u64, pages_1based: &[u32], degrees: i32) -> Result<String, MobileError> {
        self.execute(
            "page_rotate",
            json!({ "doc": doc, "pages": pages_1based, "degrees": degrees }),
        )
    }

    pub fn rotate_page(&self, doc: u64, page_1based: u32, degrees: i32) -> Result<String, MobileError> {
        self.rotate_pages(doc, &[page_1based], degrees)
    }

    pub fn move_pages(&self, doc: u64, pages_1based: &[u32], to_1based: u32) -> Result<String, MobileError> {
        self.execute(
            "page_move",
            json!({ "doc": doc, "pages": pages_1based, "to": to_1based }),
        )
    }

    pub fn extract_pages(&self, doc: u64, pages_1based: &[u32], out_path: &str) -> Result<String, MobileError> {
        self.execute(
            "page_extract",
            json!({ "doc": doc, "pages": pages_1based, "out": out_path, "open": false }),
        )
    }

    pub fn combine_pdfs(&self, paths: &[String], out_path: &str) -> Result<String, MobileError> {
        self.execute(
            "doc_combine",
            json!({ "paths": paths, "out": out_path, "open": false }),
        )
    }

    pub fn split_pdf(&self, doc: u64, every: u32, out_dir: &str) -> Result<String, MobileError> {
        self.execute(
            "doc_split",
            json!({ "doc": doc, "every": every.max(1), "out_dir": out_dir }),
        )
    }

    pub fn split_pdf_file(&self, path: &str, every: u32, out_dir: &str) -> Result<String, MobileError> {
        let info = self.open(path, None)?;
        let res = self.split_pdf(info.id, every, out_dir);
        let _ = self.close(info.id, true);
        res
    }

    pub fn images_to_pdf(
        &self,
        paths: &[String],
        dpi: Option<f64>,
        out_path: &str,
    ) -> Result<String, MobileError> {
        if paths.is_empty() {
            return Err(MobileError::Command("Select at least one image".into()));
        }
        let mut args = json!({ "from": "images", "paths": paths });
        if let (Some(d), Some(obj)) = (dpi, args.as_object_mut()) {
            obj.insert("dpi".into(), json!(d.clamp(1.0, 1200.0)));
        }
        let raw = self.execute("doc_create", args)?;
        let doc = extract_doc_id(&raw)?;
        let res = self.save_pdf(doc, Some(out_path));
        let _ = self.close(doc, true);
        res
    }

    pub fn office_to_pdf(&self, path: &str, out_path: &str) -> Result<String, MobileError> {
        let raw = self.execute("doc_create", json!({ "from": "office", "path": path }))?;
        let doc = extract_doc_id(&raw)?;
        let res = self.save_pdf(doc, Some(out_path));
        let _ = self.close(doc, true);
        res
    }

    /// Encrypt a PDF with a single open password using AES-256.
    pub fn protect_pdf(
        &self,
        in_path: &str,
        out_path: &str,
        password: &str,
    ) -> Result<String, MobileError> {
        let pw = password.trim();
        if pw.is_empty() {
            return Err(MobileError::Command("Enter a password to lock this PDF.".into()));
        }
        let info = self.open(in_path, None)?;
        let args = json!({
            "doc": info.id,
            "open_password": pw,
            "compatibility": "aes-256",
        });
        let res = self
            .execute("doc_protect", args)
            .and_then(|_| self.save_pdf(info.id, Some(out_path)));
        let _ = self.close(info.id, true);
        res
    }

    /// Test whether the supplied password (and optional owner password) can unlock `in_path`
    /// without prompting for a save destination first.
    pub fn probe_unlock(
        &self,
        in_path: &str,
        password: Option<&str>,
        owner_password: Option<&str>,
    ) -> Result<(), UnlockError> {
        let open_pw = password.filter(|s| !s.is_empty());
        let owner_pw = owner_password.filter(|s| !s.is_empty());
        let attempt = owner_pw.or(open_pw);
        let info = match self.open(in_path, attempt) {
            Ok(i) => i,
            Err(MobileError::NeedsPassword) => {
                return Err(if owner_pw.is_some() {
                    UnlockError::WrongOwnerPassword
                } else {
                    UnlockError::NeedsPassword
                });
            }
            Err(MobileError::WrongPassword) => {
                return Err(if owner_pw.is_some() {
                    UnlockError::WrongOwnerPassword
                } else {
                    UnlockError::WrongPassword
                });
            }
            Err(e) => return Err(UnlockError::Other(e.to_string())),
        };
        let res = self.execute("doc_unprotect", json!({ "doc": info.id }));
        let _ = self.close(info.id, true);
        match res {
            Ok(_) => Ok(()),
            Err(e) if is_owner_password_error(&e.to_string()) => {
                Err(if owner_pw.is_some() {
                    UnlockError::WrongOwnerPassword
                } else {
                    UnlockError::NeedsOwnerPassword
                })
            }
            Err(e) => Err(UnlockError::Other(e.to_string())),
        }
    }

    pub fn unlock_pdf(
        &self,
        in_path: &str,
        password: Option<&str>,
        owner_password: Option<&str>,
        out_path: &str,
    ) -> Result<String, UnlockError> {
        let open_pw = password.filter(|s| !s.is_empty());
        let owner_pw = owner_password.filter(|s| !s.is_empty());
        let attempt = owner_pw.or(open_pw);
        let info = match self.open(in_path, attempt) {
            Ok(i) => i,
            Err(MobileError::NeedsPassword) => {
                return Err(if owner_pw.is_some() {
                    UnlockError::WrongOwnerPassword
                } else {
                    UnlockError::NeedsPassword
                });
            }
            Err(MobileError::WrongPassword) => {
                return Err(if owner_pw.is_some() {
                    UnlockError::WrongOwnerPassword
                } else {
                    UnlockError::WrongPassword
                });
            }
            Err(e) => return Err(UnlockError::Other(e.to_string())),
        };
        let res = self
            .execute("doc_unprotect", json!({ "doc": info.id }))
            .and_then(|_| self.save_pdf(info.id, Some(out_path)));
        let _ = self.close(info.id, true);
        match res {
            Ok(s) => Ok(s),
            Err(e) if is_owner_password_error(&e.to_string()) => {
                Err(if owner_pw.is_some() {
                    UnlockError::WrongOwnerPassword
                } else {
                    UnlockError::NeedsOwnerPassword
                })
            }
            Err(e) => Err(UnlockError::Other(e.to_string())),
        }
    }

    /// Rotate and/or extract pages from a PDF file.
    /// `mode`: 0 = Rotate all/selected and save full PDF, 1 = Extract selected pages, 2 = Rotate & Extract.
    pub fn rotate_extract_pdf(
        &self,
        in_path: &str,
        page_spec: &str,
        degrees: i32,
        mode: i32,
        out_path: &str,
    ) -> Result<String, MobileError> {
        let info = self.open(in_path, None)?;
        let total = info.pages.len() as u32;
        let res = parse_page_range(page_spec, total).and_then(|pages| {
            let deg = degrees.rem_euclid(360);
            match mode {
                1 => self.extract_pages(info.id, &pages, out_path),
                2 => {
                    if deg != 0 {
                        self.rotate_pages(info.id, &pages, deg)?;
                    }
                    self.extract_pages(info.id, &pages, out_path)
                }
                _ => {
                    if deg != 0 {
                        self.rotate_pages(info.id, &pages, deg)?;
                    }
                    self.save_pdf(info.id, Some(out_path))
                }
            }
        });
        let _ = self.close(info.id, true);
        res
    }

    pub fn delete_pages(&self, doc: u64, pages_1based: &[u32]) -> Result<String, MobileError> {
        self.execute("page_delete", json!({ "doc": doc, "pages": pages_1based }))
    }

    pub fn duplicate_page(&self, doc: u64, page_1based: u32) -> Result<String, MobileError> {
        self.execute("page_duplicate", json!({ "doc": doc, "pages": [page_1based] }))
    }

    pub fn insert_blank_page(&self, doc: u64, at_1based: u32) -> Result<String, MobileError> {
        self.execute("page_insert_blank", json!({ "doc": doc, "at": at_1based.max(1) }))
    }

    pub fn add_comment(
        &self,
        doc: u64,
        page_1based: u32,
        text: &str,
        author: &str,
        color: &str,
        x: f32,
        y: f32,
    ) -> Result<String, MobileError> {
        self.execute(
            "comment_add",
            json!({
                "doc": doc,
                "page": page_1based,
                "type": "note",
                "contents": text,
                "author": author,
                "color": color,
                "at": [x, y]
            }),
        )
    }

    pub fn add_markup_quads(
        &self,
        doc: u64,
        page_1based: u32,
        markup_type: &str, // "highlight" | "underline" | "strikeout"
        rects: &[[f32; 4]],
        color: &str,
    ) -> Result<String, MobileError> {
        let quads: Vec<[f32; 8]> = rects
            .iter()
            .map(|&[x0, y0, x1, y1]| [x0, y0, x1, y0, x0, y1, x1, y1])
            .collect();
        let opacity = if markup_type == "highlight" { 0.58 } else { 0.85 };
        self.execute(
            "comment_add",
            json!({
                "doc": doc,
                "page": page_1based,
                "type": markup_type,
                "color": color,
                "opacity": opacity,
                "quads": quads
            }),
        )
    }

    pub fn add_highlight_on_search(
        &self,
        doc: u64,
        page_1based: u32,
        rect: [f32; 4],
        color: &str,
    ) -> Result<String, MobileError> {
        self.add_markup_quads(doc, page_1based, "highlight", &[rect], color)
    }

    pub fn add_ink_stroke(
        &self,
        doc: u64,
        page_1based: u32,
        strokes: Vec<Vec<[f32; 2]>>,
        color: &str,
        width: f32,
    ) -> Result<String, MobileError> {
        self.execute(
            "comment_add",
            json!({
                "doc": doc,
                "page": page_1based,
                "type": "ink",
                "color": color,
                "width": width,
                "strokes": strokes
            }),
        )
    }

    pub fn list_added_text(&self, doc: u64) -> Result<Vec<AddedTextItem>, MobileError> {
        let raw = self.execute("content_list", json!({ "doc": doc }))?;
        let val: Value = serde_json::from_str(&raw).map_err(|e| MobileError::Command(e.to_string()))?;
        let Some(items) = val.get("items").and_then(|x| x.as_array()) else {
            return Ok(Vec::new());
        };
        let mut out = Vec::new();
        for it in items {
            if it.get("type").and_then(|t| t.as_str()) != Some("text") {
                continue;
            }
            let page_1 = it.get("page").and_then(|v| v.as_u64()).unwrap_or(1) as u32;
            let index = it.get("index").and_then(|v| v.as_u64()).unwrap_or(1) as u32;
            let text = it.get("text").and_then(|v| v.as_str()).unwrap_or("").to_string();
            let size = it.get("size").and_then(|v| v.as_f64()).unwrap_or(14.0) as f32;
            let bold = it.get("bold").and_then(|v| v.as_bool()).unwrap_or(false);
            let italic = it.get("italic").and_then(|v| v.as_bool()).unwrap_or(false);
            let font = it.get("font").and_then(|v| v.as_str()).unwrap_or("helvetica").to_string();
            let rect = it
                .get("rect")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    [
                        arr.first().and_then(|x| x.as_f64()).unwrap_or(72.0) as f32,
                        arr.get(1).and_then(|x| x.as_f64()).unwrap_or(72.0) as f32,
                        arr.get(2).and_then(|x| x.as_f64()).unwrap_or(272.0) as f32,
                        arr.get(3).and_then(|x| x.as_f64()).unwrap_or(92.0) as f32,
                    ]
                })
                .unwrap_or([72.0, 72.0, 272.0, 92.0]);
            out.push(AddedTextItem {
                page: page_1.saturating_sub(1),
                index,
                text,
                rect,
                font,
                size,
                bold,
                italic,
            });
        }
        Ok(out)
    }

    pub fn add_page_text(
        &self,
        doc: u64,
        page_1based: u32,
        text: &str,
        at: [f32; 2],
        width: f32,
        size: f32,
        bold: bool,
        italic: bool,
        color: &str,
    ) -> Result<String, MobileError> {
        self.execute(
            "page_add_text",
            json!({
                "doc": doc,
                "page": page_1based,
                "text": text,
                "at": at,
                "width": width,
                "font": "helvetica",
                "size": size.clamp(6.0, 144.0),
                "bold": bold,
                "italic": italic,
                "color": color
            }),
        )
    }

    pub fn update_page_text(
        &self,
        doc: u64,
        page_1based: u32,
        index: u32,
        text: &str,
        size: f32,
        bold: bool,
        italic: bool,
        color: &str,
    ) -> Result<String, MobileError> {
        self.execute(
            "content_update",
            json!({
                "doc": doc,
                "page": page_1based,
                "index": index,
                "text": text,
                "size": size.clamp(6.0, 144.0),
                "bold": bold,
                "italic": italic,
                "color": color
            }),
        )
    }

    pub fn delete_page_content(
        &self,
        doc: u64,
        page_1based: u32,
        index: u32,
    ) -> Result<String, MobileError> {
        self.execute(
            "content_delete",
            json!({
                "doc": doc,
                "page": page_1based,
                "index": index
            }),
        )
    }

    pub fn add_ink_signature(
        &self,
        doc: u64,
        page_1based: u32,
        strokes: Vec<Vec<[f32; 2]>>,
        color: &str,
    ) -> Result<String, MobileError> {
        self.execute(
            "comment_add",
            json!({
                "doc": doc,
                "page": page_1based,
                "type": "ink",
                "color": color,
                "strokes": strokes
            }),
        )
    }

    pub fn add_text_signature(
        &self,
        doc: u64,
        page_1based: u32,
        text: &str,
        rect: [f32; 4],
        font_size: f32,
    ) -> Result<String, MobileError> {
        self.execute(
            "comment_add",
            json!({
                "doc": doc,
                "page": page_1based,
                "type": "textbox",
                "contents": text,
                "rect": rect,
                "font_size": font_size,
                "color": "#172033"
            }),
        )
    }

    pub fn add_image_signature(
        &self,
        doc: u64,
        page_1based: u32,
        image_path: &str,
        rect: [f32; 4],
    ) -> Result<String, MobileError> {
        self.execute(
            "stamp_custom",
            json!({
                "doc": doc,
                "page": page_1based,
                "path": image_path,
                "rect": rect
            }),
        )
    }

    pub fn add_highlight_find(
        &self,
        doc: u64,
        page_1based: u32,
        needle: &str,
        all: bool,
        color: &str,
    ) -> Result<String, MobileError> {
        self.execute(
            "comment_add",
            json!({
                "doc": doc,
                "page": page_1based,
                "type": "highlight",
                "find": needle,
                "all": all,
                "color": color,
                "opacity": 0.58
            }),
        )
    }

    pub fn delete_comment(&self, doc: u64, page_1based: u32, index: u32) -> Result<String, MobileError> {
        self.execute(
            "comment_delete",
            json!({ "doc": doc, "page": page_1based, "index": index }),
        )
    }

    pub fn export_highlights(&self, doc: u64, markdown: bool, notes: bool) -> Result<String, MobileError> {
        self.session.export_highlights(doc, markdown, notes)
    }

    pub fn export_pdf_text(&self, doc: u64, page_1based: Option<u32>) -> Result<String, MobileError> {
        let mut args = json!({ "doc": doc });
        if let Some(p) = page_1based {
            args["pages"] = json!([p]);
        }
        let raw = self.execute("text_extract", args)?;
        // Parse structured JSON output from `text_extract` into clean readable plain text
        if let Ok(val) = serde_json::from_str::<Value>(&raw) {
            if let Some(pages) = val.get("pages").and_then(|p| p.as_array()) {
                let mut out = String::new();
                for (i, entry) in pages.iter().enumerate() {
                    let page_num = entry
                        .get("page")
                        .and_then(|n| n.as_u64())
                        .unwrap_or((i + 1) as u64);
                    let txt = entry.get("text").and_then(|t| t.as_str()).unwrap_or("");
                    if pages.len() > 1 {
                        if !out.is_empty() {
                            out.push_str("\n\n");
                        }
                        out.push_str(&format!("--- Page {page_num} ---\n"));
                    }
                    out.push_str(txt.trim_end());
                }
                return Ok(out);
            }
        }
        Ok(raw)
    }

    pub fn set_metadata(&self, doc: u64, key: &str, value: &str) -> Result<String, MobileError> {
        self.execute("doc_set_info", json!({ "doc": doc, "key": key, "value": value }))
    }

    #[allow(dead_code)]
    pub fn set_reading_mode(&self, doc: u64, mode: &str) -> Result<String, MobileError> {
        self.execute("view_reading_colors", json!({ "doc": doc, "mode": mode }))
    }

    // ---- Office (Word / Slides / Sheets) ----

    pub fn word_command(&self, doc: u64, command: &str, params: Value) -> Result<String, MobileError> {
        self.session.word_command(doc, command.into(), params.to_string())
    }

    pub fn word_select_coords(
        &self,
        doc: u64,
        anchor: (u32, f32, f32),
        focus: (u32, f32, f32),
    ) -> Result<(), MobileError> {
        self.word_command(
            doc,
            "caret.set",
            json!({ "page": anchor.0, "x": anchor.1, "y": anchor.2 }),
        )?;
        self.word_command(
            doc,
            "caret.set",
            json!({ "page": focus.0, "x": focus.1, "y": focus.2, "extend": true }),
        )?;
        Ok(())
    }

    pub fn word_markup_selection(
        &self,
        doc: u64,
        anchor: (u32, f32, f32),
        focus: (u32, f32, f32),
        kind: &str,
        color_name: &str,
    ) -> Result<String, MobileError> {
        self.word_select_coords(doc, anchor, focus)?;
        match kind {
            "underline" => self.word_command(doc, "format.underline", json!({})),
            "strikeout" => self.word_command(doc, "format.strikethrough", json!({})),
            _ => self.word_command(doc, "format.highlight", json!({ "color": color_name })),
        }
    }

    pub fn word_insert_blank_page(
        &self,
        doc: u64,
        page_0based: u32,
        page_w: f32,
        page_h: f32,
    ) -> Result<String, MobileError> {
        // Place caret at the bottom-right of the active page (WordCraft snaps to end of page text).
        let _ = self.word_command(
            doc,
            "caret.set",
            json!({ "page": page_0based, "x": page_w.max(1.0), "y": page_h.max(1.0) }),
        );
        self.word_command(doc, "insert.blankPage", json!({}))
    }

    pub fn word_rotate_page(&self, doc: u64, page_0based: u32) -> Result<String, MobileError> {
        let _ = self.word_command(doc, "caret.set", json!({ "page": page_0based, "x": 1.0, "y": 1.0 }));
        self.word_command(doc, "layout.orientation", json!({ "apply": "document" }))
    }

    pub fn word_duplicate_page(&self, doc: u64, page_0based: u32) -> Result<String, MobileError> {
        self.word_command(doc, "page.duplicate", json!({ "page": page_0based }))
    }

    pub fn word_delete_pages(&self, doc: u64, pages_0based: &[u32]) -> Result<String, MobileError> {
        self.word_command(doc, "page.delete", json!({ "pages": pages_0based }))
    }

    pub fn word_move_page(&self, doc: u64, from_0based: u32, to_0based: u32) -> Result<String, MobileError> {
        self.word_command(doc, "page.move", json!({ "from": from_0based, "to": to_0based }))
    }

    pub fn word_extract_pages(&self, doc: u64, pages_1based: &[u32], out_path: &str) -> Result<String, MobileError> {
        let total = self.document(doc)?.pages.len() as u32;
        if total == 0 {
            return Err(MobileError::Command("document has no pages".into()));
        }
        let keep: std::collections::HashSet<u32> = pages_1based
            .iter()
            .filter_map(|&p| (p >= 1 && p <= total).then_some(p - 1))
            .collect();
        if keep.is_empty() {
            return Err(MobileError::Command("no valid pages selected to extract".into()));
        }
        let to_delete: Vec<u32> = (0..total).filter(|p| !keep.contains(p)).collect();

        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let tmp_path = std::env::temp_dir().join(format!(
            "{}_word_extract_{}_{}_{}.docx",
            crate::models::APP_ID,
            doc,
            std::process::id(),
            nanos
        ));
        let tmp_str = tmp_path.to_string_lossy().into_owned();

        // export_office captures unsaved edits without clearing the live document's dirty flag.
        self.export_office(doc, "docx", &tmp_str)?;
        if to_delete.is_empty() {
            let res = std::fs::copy(&tmp_path, out_path)
                .map(|_| out_path.to_string())
                .map_err(|e| MobileError::Command(format!("could not write {out_path}: {e}")));
            let _ = std::fs::remove_file(&tmp_path);
            return res;
        }

        let res = (|| {
            let tmp_doc = self.open(&tmp_str, None)?.id;
            let op_res = self
                .word_delete_pages(tmp_doc, &to_delete)
                .and_then(|_| self.save_office(tmp_doc, out_path));
            let _ = self.close(tmp_doc, true);
            op_res.map(|_| out_path.to_string())
        })();
        let _ = std::fs::remove_file(&tmp_path);
        res
    }

    pub fn word_merge_file(&self, doc: u64, path: &str) -> Result<String, MobileError> {
        self.word_command(doc, "page.merge", json!({ "path": path }))
    }

    pub fn word_paragraph_at(&self, doc: u64, page: u32, x: f32, y: f32) -> Result<Option<WordParagraph>, MobileError> {
        self.session.word_paragraph_at(doc, page, x, y)
    }

    pub fn word_caret(&self, doc: u64) -> Option<WordCaret> {
        self.session.word_caret(doc)
    }

    pub fn save_office(&self, doc: u64, path: &str) -> Result<(), MobileError> {
        self.session.save_office(doc, path.to_string())
    }

    pub fn export_office(&self, doc: u64, format: &str, path: &str) -> Result<(), MobileError> {
        self.session.export_office(doc, format.to_string(), path.to_string())
    }

    pub fn export_formats(&self, doc: u64) -> Vec<String> {
        self.session.export_formats(doc)
    }

    pub fn sheets(&self, doc: u64) -> Result<Vec<SheetInfo>, MobileError> {
        self.session.sheets(doc)
    }

    pub fn sheet_axes_range(
        &self,
        doc: u64,
        sheet: u32,
        row0: u32,
        rows: u32,
        col0: u32,
        cols: u32,
    ) -> Result<SheetAxes, MobileError> {
        self.session.sheet_axes(doc, sheet, row0, rows, col0, cols)
    }

    pub fn sheet_cells_range(
        &self,
        doc: u64,
        sheet: u32,
        row0: u32,
        rows: u32,
        col0: u32,
        cols: u32,
    ) -> Result<Vec<CellView>, MobileError> {
        self.session.sheet_cells(doc, sheet, row0, rows, col0, cols)
    }

    pub fn sheet_stats(
        &self,
        doc: u64,
        sheet: u32,
        area: CellSpan,
    ) -> Result<SheetStats, MobileError> {
        self.session.sheet_stats(doc, sheet, area)
    }

    pub fn sheet_find(
        &self,
        doc: u64,
        sheet: u32,
        query: &str,
        case_sensitive: bool,
        limit: u32,
    ) -> Result<Vec<CellSpan>, MobileError> {
        self.session.sheet_find(doc, sheet, query.to_string(), case_sensitive, limit)
    }

    pub fn sheet_command(
        &self,
        doc: u64,
        sheet: u32,
        area: CellSpan,
        command: &str,
        params: serde_json::Value,
    ) -> Result<String, MobileError> {
        self.session
            .sheet_command(doc, sheet, area, command.to_string(), params.to_string())
    }

    pub fn sheet_input(&self, doc: u64, sheet: u32, row: u32, col: u32) -> Result<String, MobileError> {
        self.session.sheet_input(doc, sheet, row, col)
    }

    pub fn sheet_set_cell(&self, doc: u64, sheet: u32, row: u32, col: u32, input: &str) -> Result<(), MobileError> {
        self.session.sheet_set_cell(doc, sheet, row, col, input.to_string())
    }

    // ---- Markdown (pure Rust pulldown-cmark) ----

    pub fn parse_markdown(&self, source: &str) -> Vec<SimpleMdBlock> {
        let opts = Options::ENABLE_TASKLISTS | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TABLES;
        let parser = Parser::new_ext(source, opts);
        let mut blocks = Vec::new();
        let mut cur_kind: Option<&'static str> = None;
        let mut cur_text = String::new();
        let mut cur_is_task = false;
        let mut cur_checked = false;

        let flush = |blocks: &mut Vec<SimpleMdBlock>,
                     kind: &mut Option<&'static str>,
                     text: &mut String,
                     is_task: &mut bool,
                     checked: &mut bool| {
            if let Some(k) = kind.take() {
                let trimmed = text.trim().to_string();
                if !trimmed.is_empty() || k == "rule" {
                    blocks.push(SimpleMdBlock {
                        kind: k,
                        text: trimmed,
                        is_task: *is_task,
                        checked: *checked,
                    });
                }
            }
            text.clear();
            *is_task = false;
            *checked = false;
        };

        for ev in parser {
            match ev {
                Event::Start(Tag::Heading { level, .. }) => {
                    flush(&mut blocks, &mut cur_kind, &mut cur_text, &mut cur_is_task, &mut cur_checked);
                    cur_kind = Some(match level {
                        HeadingLevel::H1 => "h1",
                        _ => "h2",
                    });
                }
                Event::Start(Tag::Paragraph) => {
                    if cur_kind.is_none() {
                        cur_kind = Some("p");
                    }
                }
                Event::Start(Tag::Item) => {
                    flush(&mut blocks, &mut cur_kind, &mut cur_text, &mut cur_is_task, &mut cur_checked);
                    cur_kind = Some("item");
                }
                Event::Start(Tag::BlockQuote(_)) => {
                    flush(&mut blocks, &mut cur_kind, &mut cur_text, &mut cur_is_task, &mut cur_checked);
                    cur_kind = Some("quote");
                }
                Event::Start(Tag::CodeBlock(_)) => {
                    flush(&mut blocks, &mut cur_kind, &mut cur_text, &mut cur_is_task, &mut cur_checked);
                    cur_kind = Some("code");
                }
                Event::TaskListMarker(c) => {
                    cur_is_task = true;
                    cur_checked = c;
                }
                Event::Text(t) | Event::Code(t) => {
                    cur_text.push_str(&t);
                }
                Event::SoftBreak | Event::HardBreak => {
                    cur_text.push('\n');
                }
                Event::Rule => {
                    flush(&mut blocks, &mut cur_kind, &mut cur_text, &mut cur_is_task, &mut cur_checked);
                    blocks.push(SimpleMdBlock {
                        kind: "rule",
                        text: String::new(),
                        is_task: false,
                        checked: false,
                    });
                }
                Event::End(
                    TagEnd::Heading(_)
                    | TagEnd::Paragraph
                    | TagEnd::Item
                    | TagEnd::BlockQuote(_)
                    | TagEnd::CodeBlock,
                ) => {
                    flush(&mut blocks, &mut cur_kind, &mut cur_text, &mut cur_is_task, &mut cur_checked);
                }
                _ => {}
            }
        }
        flush(&mut blocks, &mut cur_kind, &mut cur_text, &mut cur_is_task, &mut cur_checked);
        blocks
    }

    pub fn release_memory(&self) {
        self.session.release_memory();
        self.photo.release();
    }
}

pub fn extract_doc_id(raw: &str) -> Result<u64, MobileError> {
    let val: Value = serde_json::from_str(raw)
        .map_err(|e| MobileError::Command(format!("invalid engine response: {e}")))?;
    val.get("doc")
        .or_else(|| val.get("id"))
        .and_then(Value::as_u64)
        .ok_or_else(|| MobileError::Command("engine did not return a document id".into()))
}

/// Parse a 1-based page range string such as `""`, `"all"`, `"1,3-5"` safely without panicking.
pub fn parse_page_range(spec: &str, max_page: u32) -> Result<Vec<u32>, MobileError> {
    if max_page == 0 {
        return Err(MobileError::Command("Document has no pages".into()));
    }
    let trimmed = spec.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("all") {
        return Ok((1..=max_page).collect());
    }
    let mut out = std::collections::BTreeSet::new();
    for part in trimmed.split(',') {
        let tok = part.trim();
        if tok.is_empty() {
            continue;
        }
        if let Some((a, b)) = tok.split_once('-') {
            let start = a
                .trim()
                .parse::<u32>()
                .map_err(|_| MobileError::Command(format!("Invalid page range: {tok}")))?;
            let end = b
                .trim()
                .parse::<u32>()
                .map_err(|_| MobileError::Command(format!("Invalid page range: {tok}")))?;
            if start == 0 || end == 0 || start > end || end > max_page {
                return Err(MobileError::Command(format!(
                    "Page range {tok} is out of bounds (1-{max_page})"
                )));
            }
            for p in start..=end {
                out.insert(p);
            }
        } else {
            let p = tok
                .parse::<u32>()
                .map_err(|_| MobileError::Command(format!("Invalid page number: {tok}")))?;
            if p == 0 || p > max_page {
                return Err(MobileError::Command(format!(
                    "Page {p} is out of bounds (1-{max_page})"
                )));
            }
            out.insert(p);
        }
    }
    if out.is_empty() {
        return Err(MobileError::Command("No pages specified".into()));
    }
    Ok(out.into_iter().collect())
}

pub struct AddedTextItem {
    pub page: u32,   // 0-based
    pub index: u32,  // 1-based per page
    pub text: String,
    pub rect: [f32; 4],
    pub font: String,
    pub size: f32,
    pub bold: bool,
    pub italic: bool,
}

pub struct SimpleMdBlock {
    pub kind: &'static str,
    pub text: String,
    pub is_task: bool,
    pub checked: bool,
}

fn detect_locale() -> String {
    std::env::var("LC_ALL")
        .or_else(|_| std::env::var("LANG"))
        .ok()
        .and_then(|s| s.split('.').next().map(|p| p.replace('_', "-")))
        .filter(|s| !s.is_empty() && s != "C" && s != "POSIX")
        .unwrap_or_else(|| "en-US".into())
}
