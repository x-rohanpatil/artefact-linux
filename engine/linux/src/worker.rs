//! Background worker threads so heavy PDF/Office/thumbnail/portal work never blocks Slint's UI thread.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::thread;

use artefact::{
    CellSpan, CellView, CommentInfo, DocumentInfo, DocumentKind, MobileError, OutlineEntry,
    RenderedImage, SearchHit, SheetInfo,
};
use deckcraft_model::Presentation;

use crate::engine_bridge::EngineBridge;
use crate::models::APP_ID;
use crate::portal;

#[derive(Debug, Clone)]
pub enum ToolKind {
    MergePdfs,
    SplitPdf,
    ImagesToPdf,
    OfficeToPdf,
    ProtectPdf,
    UnlockPdf,
    RotateExtractPdf,
}

impl ToolKind {
    pub fn from_id(id: i32) -> Option<Self> {
        match id {
            1 => Some(Self::MergePdfs),
            2 => Some(Self::SplitPdf),
            3 => Some(Self::ImagesToPdf),
            4 => Some(Self::OfficeToPdf),
            5 => Some(Self::ProtectPdf),
            6 => Some(Self::UnlockPdf),
            7 => Some(Self::RotateExtractPdf),
            _ => None,
        }
    }

    pub fn id(&self) -> i32 {
        match self {
            Self::MergePdfs => 1,
            Self::SplitPdf => 2,
            Self::ImagesToPdf => 3,
            Self::OfficeToPdf => 4,
            Self::ProtectPdf => 5,
            Self::UnlockPdf => 6,
            Self::RotateExtractPdf => 7,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ToolRunOptions {
    pub kind: ToolKind,
    pub paths: Vec<String>,
    pub split_every: u32,
    pub image_dpi: Option<f64>,
    pub open_password: String,
    pub owner_password: String,
    pub page_spec: String,
    pub rotate_deg: i32,
    pub rotate_extract_mode: i32,
}

#[derive(Debug)]
pub enum WorkerJob {
    OpenFile {
        path: String,
        password: Option<String>,
    },
    RenderPage {
        doc_id: u64,
        page: u32,
        scale: f32,
        zoom_bucket: i32,
        request_id: u64,
        epoch: u64,
        kind: DocumentKind,
        rotation_deg: i32,
    },
    RenderThumbnail {
        path: String,
        max_side: u32,
    },
    LoadSheet {
        doc_id: u64,
        sheet: u32,
        row0: u32,
        rows: u32,
        col0: u32,
        cols: u32,
    },
    Search {
        doc_id: u64,
        kind: DocumentKind,
        sheet: u32,
        page_count: u32,
        query: String,
        case_sensitive: bool,
    },
    RunSave {
        doc_id: u64,
        kind: DocumentKind,
        path: String,
        save_as: bool,
    },
    RunExport {
        doc_id: u64,
        kind: DocumentKind,
        format: String,
        out_path: String,
    },
    PickOpenDocument {
        current_folder: Option<PathBuf>,
    },
    PickMergeDocuments {
        base_path: String,
        base_stem: String,
        current_folder: Option<PathBuf>,
    },
    PickMergeWord {
        doc_id: u64,
        current_folder: Option<PathBuf>,
    },
    PickSignatureImage {
        doc_id: u64,
        page_1based: u32,
        rect: [f32; 4],
    },
    PickSplitFolder {
        doc_id: u64,
        every: u32,
    },
    PickExtractDestination {
        doc_id: u64,
        is_word: bool,
        pages_1based: Vec<u32>,
        suggested_name: String,
        preferred_folder: Option<PathBuf>,
    },
    PickFolder,
    PickSaveDocument {
        title: String,
        suggested_name: String,
        preferred_folder: Option<PathBuf>,
        extension: Option<String>,
        doc_id: u64,
        kind: DocumentKind,
        export_format: Option<String>,
    },
    RefreshDocState {
        doc_id: u64,
        page: u32,
        scale: f32,
        zoom_bucket: i32,
        request_id: u64,
        rotation_deg: i32,
    },
    BlurBackdrop {
        image: RenderedImage,
        request_id: u64,
    },
    PickExportSettings {
        current_folder: Option<PathBuf>,
    },
    PickImportSettings {
        current_folder: Option<PathBuf>,
    },
    ToolPickFiles {
        kind: ToolKind,
        append: bool,
        current_folder: Option<PathBuf>,
    },
    ToolRunWithSaveDialog {
        opts: ToolRunOptions,
        suggested_name: String,
        current_folder: Option<PathBuf>,
    },
    DetectSystemDark,
    OpenPathExternal {
        path: String,
        success_message: Option<String>,
    },
    RevealFile {
        path: String,
    },
    Shutdown,
}

#[derive(Debug)]
pub enum WorkerEvent {
    FileOpened {
        info: DocumentInfo,
        outline: Vec<OutlineEntry>,
        comments: Vec<CommentInfo>,
        sheets: Vec<SheetInfo>,
        export_formats: Vec<String>,
    },
    OpenNeedsPassword {
        path: String,
        wrong: bool,
    },
    OpenFailed {
        path: String,
        error: String,
    },
    PageRendered {
        doc_id: u64,
        page: u32,
        zoom_bucket: i32,
        request_id: u64,
        image: RenderedImage,
        page_text: String,
        slide_notes: String,
    },
    PageRenderFailed {
        doc_id: u64,
        page: u32,
        zoom_bucket: i32,
        error: String,
    },
    ThumbnailReady {
        path: String,
        image: RenderedImage,
    },
    SheetLoaded {
        doc_id: u64,
        sheet: u32,
        info: SheetInfo,
        col_widths_pt: Vec<f32>,
        cells: Vec<CellView>,
    },
    SearchFinished {
        doc_id: u64,
        query: String,
        hits: Vec<SearchHit>,
    },
    SheetSearchFinished {
        doc_id: u64,
        sheet: u32,
        query: String,
        hits: Vec<CellSpan>,
    },
    DocRefreshed {
        info: DocumentInfo,
        outline: Vec<OutlineEntry>,
        comments: Vec<CommentInfo>,
    },
    Saved {
        doc_id: u64,
        path: String,
        message: String,
    },
    Exported {
        path: String,
        message: String,
    },
    Error {
        message: String,
    },
    DialogPickedFile(PathBuf),
    DialogPickedFolder(PathBuf),
    MergeCompleted {
        out_path: String,
    },
    WordMerged {
        doc_id: u64,
    },
    SplitCompleted {
        out_dir: String,
    },
    ExtractCompleted {
        out_path: String,
    },
    SignatureAdded,
    ModalBackdropReady {
        image: RenderedImage,
        request_id: u64,
    },
    SettingsExportPicked(PathBuf),
    SettingsImportPicked(PathBuf),
    ToolFilesPicked {
        kind: ToolKind,
        append: bool,
        paths: Vec<String>,
    },
    ToolProgress {
        kind: ToolKind,
        message: String,
        fraction: f32,
    },
    ToolFinished {
        kind: ToolKind,
        message: String,
        result_path: String,
        is_dir: bool,
    },
    ToolFailed {
        kind: ToolKind,
        error: String,
    },
    ToolUnlockError {
        needs_owner_password: bool,
        message: String,
    },
    ToolCancelled,
    SystemDarkDetected(bool),
    Toast {
        message: String,
        error: bool,
    },
}

pub struct WorkerPool {
    tx: Sender<WorkerJob>,
    render_epoch: Arc<AtomicU64>,
    invert_pdf_pages: Arc<AtomicBool>,
    deck_map: Arc<Mutex<HashMap<u64, Arc<Presentation>>>>,
}

impl WorkerPool {
    pub fn spawn<F>(engine: Arc<EngineBridge>, on_event: F) -> Self
    where
        F: Fn(WorkerEvent) + Send + Sync + 'static,
    {
        let (tx, rx) = mpsc::channel::<WorkerJob>();
        let on_event = Arc::new(on_event);
        let render_epoch = Arc::new(AtomicU64::new(0));
        let worker_epoch = render_epoch.clone();
        let invert_pdf_pages = Arc::new(AtomicBool::new(false));
        let worker_invert = invert_pdf_pages.clone();
        let deck_map: Arc<Mutex<HashMap<u64, Arc<Presentation>>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let worker_decks = deck_map.clone();
        let theme_probe_in_flight = Arc::new(AtomicBool::new(false));
        if let Err(e) = thread::Builder::new()
            .name(format!("{APP_ID}-worker"))
            .spawn(move || {
                while let Ok(job) = rx.recv() {
                    match job {
                        WorkerJob::Shutdown => break,
                        WorkerJob::DetectSystemDark => {
                            if !theme_probe_in_flight.swap(true, Ordering::AcqRel) {
                                let cb = on_event.clone();
                                let flag = theme_probe_in_flight.clone();
                                thread::spawn(move || {
                                    let dark = portal::detect_system_dark();
                                    flag.store(false, Ordering::Release);
                                    cb(WorkerEvent::SystemDarkDetected(dark));
                                });
                            }
                        }
                        WorkerJob::OpenPathExternal {
                            path,
                            success_message,
                        } => {
                            let cb = on_event.clone();
                            thread::spawn(move || match portal::open_path_external(&path) {
                                Ok(()) => {
                                    if let Some(message) = success_message {
                                        cb(WorkerEvent::Toast {
                                            message,
                                            error: false,
                                        });
                                    }
                                }
                                Err(e) => cb(WorkerEvent::Toast {
                                    message: e,
                                    error: true,
                                }),
                            });
                        }
                        WorkerJob::RevealFile { path } => {
                            let cb = on_event.clone();
                            thread::spawn(move || match portal::share_or_reveal_file(&path) {
                                Ok(()) => cb(WorkerEvent::Toast {
                                    message: "Opened in file manager to share".into(),
                                    error: false,
                                }),
                                Err(e) => cb(WorkerEvent::Toast {
                                    message: e,
                                    error: true,
                                }),
                            });
                        }
                        WorkerJob::BlurBackdrop { image, request_id } => {
                            let blurred = blur_rgba_downsampled(&image, 4, 6);
                            on_event(WorkerEvent::ModalBackdropReady {
                                image: blurred,
                                request_id,
                            });
                        }
                        WorkerJob::PickExportSettings { current_folder } => {
                            let cb = on_event.clone();
                            thread::spawn(move || {
                                if let Some(path) = portal::save_file_dialog(
                                    "Export Settings Backup",
                                    &format!("{APP_ID}-settings.json"),
                                    current_folder,
                                    Some("json"),
                                ) {
                                    cb(WorkerEvent::SettingsExportPicked(path));
                                }
                            });
                        }
                        WorkerJob::PickImportSettings { current_folder } => {
                            let cb = on_event.clone();
                            thread::spawn(move || {
                                if let Some(path) = portal::open_json_dialog(current_folder) {
                                    cb(WorkerEvent::SettingsImportPicked(path));
                                }
                            });
                        }
                        WorkerJob::ToolPickFiles {
                            kind,
                            append,
                            current_folder,
                        } => {
                            let cb = on_event.clone();
                            thread::spawn(move || {
                                let picked: Vec<PathBuf> = match kind {
                                    ToolKind::MergePdfs => {
                                        portal::open_multiple_pdfs_dialog(current_folder)
                                    }
                                    ToolKind::ImagesToPdf => {
                                        portal::open_multiple_images_dialog(current_folder)
                                    }
                                    ToolKind::OfficeToPdf => {
                                        portal::open_office_dialog(current_folder)
                                            .into_iter()
                                            .collect()
                                    }
                                    ToolKind::SplitPdf
                                    | ToolKind::ProtectPdf
                                    | ToolKind::UnlockPdf
                                    | ToolKind::RotateExtractPdf => {
                                        portal::open_single_pdf_dialog(current_folder)
                                            .into_iter()
                                            .collect()
                                    }
                                };
                                let paths: Vec<String> = picked
                                    .into_iter()
                                    .map(|p| p.to_string_lossy().into_owned())
                                    .collect();
                                if !paths.is_empty() {
                                    cb(WorkerEvent::ToolFilesPicked {
                                        kind,
                                        append,
                                        paths,
                                    });
                                }
                            });
                        }
                        WorkerJob::ToolRunWithSaveDialog {
                            opts,
                            suggested_name,
                            current_folder,
                        } => {
                            let cb = on_event.clone();
                            let eng = engine.clone();
                            thread::spawn(move || {
                                let is_dir = matches!(opts.kind, ToolKind::SplitPdf);
                                let kind = opts.kind.clone();
                                // Verify Unlock credentials before prompting for an output path so
                                // wrong / missing owner passwords show inline errors without toasts.
                                if matches!(kind, ToolKind::UnlockPdf) {
                                    let Some(first) = opts.paths.first().map(String::as_str) else {
                                        cb(WorkerEvent::ToolUnlockError {
                                            needs_owner_password: false,
                                            message: "Choose a PDF file first.".into(),
                                        });
                                        return;
                                    };
                                    cb(WorkerEvent::ToolProgress {
                                        kind: kind.clone(),
                                        message: "Checking password…".into(),
                                        fraction: 0.25,
                                    });
                                    if let Err(err) = eng.probe_unlock(
                                        first,
                                        Some(opts.open_password.as_str()),
                                        Some(opts.owner_password.as_str()),
                                    ) {
                                        cb(WorkerEvent::ToolUnlockError {
                                            needs_owner_password: matches!(
                                                err,
                                                crate::engine_bridge::UnlockError::NeedsOwnerPassword
                                                    | crate::engine_bridge::UnlockError::WrongOwnerPassword
                                            ),
                                            message: err.to_string(),
                                        });
                                        return;
                                    }
                                }
                                let dest = if is_dir {
                                    portal::open_folder_dialog_titled(
                                        "Choose Output Folder for Split PDF",
                                        "Save Here",
                                    )
                                } else {
                                    portal::save_file_dialog(
                                        "Save Output PDF",
                                        &suggested_name,
                                        current_folder,
                                        Some("pdf"),
                                    )
                                };
                                let Some(dest_path) = dest else {
                                    cb(WorkerEvent::ToolCancelled);
                                    return;
                                };
                                let dest_str = dest_path.to_string_lossy().into_owned();
                                cb(WorkerEvent::ToolProgress {
                                    kind: kind.clone(),
                                    message: "Running tool…".into(),
                                    fraction: 0.55,
                                });
                                if matches!(kind, ToolKind::UnlockPdf) {
                                    let Some(first) = opts.paths.first().map(String::as_str) else {
                                        cb(WorkerEvent::ToolCancelled);
                                        return;
                                    };
                                    match eng.unlock_pdf(
                                        first,
                                        Some(opts.open_password.as_str()),
                                        Some(opts.owner_password.as_str()),
                                        &dest_str,
                                    ) {
                                        Ok(_) => cb(WorkerEvent::ToolFinished {
                                            kind,
                                            message: format!("Unlocked {}", file_name(&dest_str)),
                                            result_path: dest_str,
                                            is_dir: false,
                                        }),
                                        Err(err) => cb(WorkerEvent::ToolUnlockError {
                                            needs_owner_password: matches!(
                                                err,
                                                crate::engine_bridge::UnlockError::NeedsOwnerPassword
                                                    | crate::engine_bridge::UnlockError::WrongOwnerPassword
                                            ),
                                            message: err.to_string(),
                                        }),
                                    }
                                    return;
                                }
                                let res = run_tool_job(&eng, &opts, &dest_str);
                                match res {
                                    Ok(msg) => cb(WorkerEvent::ToolFinished {
                                        kind,
                                        message: msg,
                                        result_path: dest_str,
                                        is_dir,
                                    }),
                                    Err(e) => cb(WorkerEvent::ToolFailed {
                                        kind,
                                        error: e.to_string(),
                                    }),
                                }
                            });
                        }
                        WorkerJob::PickOpenDocument { current_folder } => {
                            let cb = on_event.clone();
                            thread::spawn(move || {
                                if let Some(path) = portal::open_document_dialog(current_folder) {
                                    cb(WorkerEvent::DialogPickedFile(path));
                                }
                            });
                        }
                        WorkerJob::PickMergeDocuments {
                            base_path,
                            base_stem,
                            current_folder,
                        } => {
                            let cb = on_event.clone();
                            let eng = engine.clone();
                            thread::spawn(move || {
                                let Some(append_path) =
                                    portal::open_single_pdf_dialog(current_folder.clone())
                                else {
                                    return;
                                };
                                let suggested = format!("{base_stem}_merged.pdf");
                                let Some(out) = portal::save_file_dialog(
                                    "Save Merged PDF",
                                    &suggested,
                                    current_folder,
                                    Some("pdf"),
                                ) else {
                                    return;
                                };
                                let paths = vec![
                                    base_path,
                                    append_path.to_string_lossy().into_owned(),
                                ];
                                let out_s = out.to_string_lossy().into_owned();
                                match eng.combine_pdfs(&paths, &out_s) {
                                    Ok(_) => cb(WorkerEvent::MergeCompleted { out_path: out_s }),
                                    Err(e) => cb(WorkerEvent::Error {
                                        message: format!("Merge failed: {e}"),
                                    }),
                                }
                            });
                        }
                        WorkerJob::PickMergeWord {
                            doc_id,
                            current_folder,
                        } => {
                            let cb = on_event.clone();
                            let eng = engine.clone();
                            thread::spawn(move || {
                                let Some(append_path) =
                                    portal::open_single_word_dialog(current_folder)
                                else {
                                    return;
                                };
                                let path_s = append_path.to_string_lossy().into_owned();
                                match eng.word_merge_file(doc_id, &path_s) {
                                    Ok(_) => cb(WorkerEvent::WordMerged { doc_id }),
                                    Err(e) => cb(WorkerEvent::Error {
                                        message: format!("Merge failed: {e}"),
                                    }),
                                }
                            });
                        }
                        WorkerJob::PickSignatureImage {
                            doc_id,
                            page_1based,
                            rect,
                        } => {
                            let cb = on_event.clone();
                            let eng = engine.clone();
                            thread::spawn(move || {
                                let Some(path) = portal::open_signature_image_dialog() else {
                                    return;
                                };
                                let p = path.to_string_lossy().into_owned();
                                match eng.add_image_signature(doc_id, page_1based, &p, rect) {
                                    Ok(_) => cb(WorkerEvent::SignatureAdded),
                                    Err(e) => cb(WorkerEvent::Error {
                                        message: format!("Signature failed: {e}"),
                                    }),
                                }
                            });
                        }
                        WorkerJob::PickSplitFolder { doc_id, every } => {
                            let cb = on_event.clone();
                            let eng = engine.clone();
                            thread::spawn(move || {
                                let Some(dir) = portal::open_folder_dialog_titled(
                                    "Choose Output Folder for Split PDFs",
                                    "Split Here",
                                ) else {
                                    return;
                                };
                                let dir_s = dir.to_string_lossy().into_owned();
                                match eng.split_pdf(doc_id, every, &dir_s) {
                                    Ok(_) => cb(WorkerEvent::SplitCompleted { out_dir: dir_s }),
                                    Err(e) => cb(WorkerEvent::Error {
                                        message: format!("Split failed: {e}"),
                                    }),
                                }
                            });
                        }
                        WorkerJob::PickExtractDestination {
                            doc_id,
                            is_word,
                            pages_1based,
                            suggested_name,
                            preferred_folder,
                        } => {
                            let cb = on_event.clone();
                            let eng = engine.clone();
                            thread::spawn(move || {
                                let ext = if is_word { "docx" } else { "pdf" };
                                let Some(out) = portal::save_file_dialog(
                                    "Extract Selected Pages",
                                    &suggested_name,
                                    preferred_folder,
                                    Some(ext),
                                ) else {
                                    return;
                                };
                                let out_s = out.to_string_lossy().into_owned();
                                let res = if is_word {
                                    eng.word_extract_pages(doc_id, &pages_1based, &out_s)
                                } else {
                                    eng.extract_pages(doc_id, &pages_1based, &out_s)
                                };
                                match res {
                                    Ok(_) => cb(WorkerEvent::ExtractCompleted { out_path: out_s }),
                                    Err(e) => cb(WorkerEvent::Error {
                                        message: format!("Extract failed: {e}"),
                                    }),
                                }
                            });
                        }
                        WorkerJob::PickFolder => {
                            let cb = on_event.clone();
                            thread::spawn(move || {
                                if let Some(path) = portal::open_folder_dialog() {
                                    cb(WorkerEvent::DialogPickedFolder(path));
                                }
                            });
                        }
                        WorkerJob::PickSaveDocument {
                            title,
                            suggested_name,
                            preferred_folder,
                            extension,
                            doc_id,
                            kind,
                            export_format,
                        } => {
                            let cb = on_event.clone();
                            let eng = engine.clone();
                            let decks = worker_decks.clone();
                            thread::spawn(move || {
                                if let Some(path) = portal::save_file_dialog(
                                    &title,
                                    &suggested_name,
                                    preferred_folder,
                                    extension.as_deref(),
                                ) {
                                    let p = path.to_string_lossy().into_owned();
                                    match export_format {
                                        Some(fmt) => run_export(&eng, &decks, doc_id, kind, &fmt, &p, &cb),
                                        None => run_save(&eng, &decks, doc_id, kind, &p, true, &cb),
                                    }
                                }
                            });
                        }
                        WorkerJob::OpenFile { path, password } => {
                            match engine.open(&path, password.as_deref()) {
                                Ok(info) => {
                                    let outline = engine.outline(info.id).unwrap_or_default();
                                    let comments = engine.comments(info.id).unwrap_or_default();
                                    let sheets = if info.kind == DocumentKind::Sheets {
                                        engine.sheets(info.id).unwrap_or_default()
                                    } else {
                                        Vec::new()
                                    };
                                    let export_formats = engine.export_formats(info.id);
                                    on_event(WorkerEvent::FileOpened {
                                        info,
                                        outline,
                                        comments,
                                        sheets,
                                        export_formats,
                                    });
                                }
                                Err(MobileError::NeedsPassword) => {
                                    on_event(WorkerEvent::OpenNeedsPassword { path, wrong: false });
                                }
                                Err(MobileError::WrongPassword) => {
                                    on_event(WorkerEvent::OpenNeedsPassword { path, wrong: true });
                                }
                                Err(e) => {
                                    on_event(WorkerEvent::OpenFailed {
                                        path,
                                        error: e.to_string(),
                                    });
                                }
                            }
                        }
                        WorkerJob::RenderPage {
                            doc_id,
                            page,
                            scale,
                            zoom_bucket,
                            request_id,
                            epoch,
                            kind,
                            rotation_deg,
                        } => {
                            // Drop stale off-screen/superseded render requests immediately
                            if epoch < worker_epoch.load(Ordering::Relaxed) {
                                continue;
                            }
                            let deck_pres = if kind == DocumentKind::Slides {
                                worker_decks.lock().ok().and_then(|m| m.get(&doc_id).cloned())
                            } else {
                                None
                            };
                            if let Some(pres) = deck_pres {
                                match crate::deck_session::render_slide_rotated(&pres, page, scale, rotation_deg) {
                                    Ok(image) => {
                                        let slide_notes = pres
                                            .slides
                                            .get(page as usize)
                                            .map(|s| s.notes.text().trim().to_string())
                                            .unwrap_or_default();
                                        let page_text = pres
                                            .slides
                                            .get(page as usize)
                                            .map(|s| {
                                                s.shapes
                                                    .iter()
                                                    .filter_map(|sh| sh.text.as_ref())
                                                    .map(|tb| tb.text())
                                                    .collect::<Vec<_>>()
                                                    .join("\n")
                                            })
                                            .unwrap_or_default();
                                        on_event(WorkerEvent::PageRendered {
                                            doc_id,
                                            page,
                                            zoom_bucket,
                                            request_id,
                                            image,
                                            page_text,
                                            slide_notes,
                                        });
                                    }
                                    Err(error) => on_event(WorkerEvent::PageRenderFailed {
                                        doc_id,
                                        page,
                                        zoom_bucket,
                                        error,
                                    }),
                                }
                                continue;
                            }
                            match engine.render_page(doc_id, page, scale) {
                                Ok(raw_image) => {
                                    let mut image = if rotation_deg != 0 {
                                        crate::render_util::rotate_rendered_image(raw_image, rotation_deg)
                                    } else {
                                        raw_image
                                    };
                                    if kind == DocumentKind::Pdf && worker_invert.load(Ordering::Acquire) {
                                        invert_pdf_rgba(&mut image);
                                    }
                                    let page_text =
                                        engine.page_text(doc_id, page).unwrap_or_default();
                                    let slide_notes = if kind == DocumentKind::Slides {
                                        engine.slide_notes(doc_id, page).unwrap_or_default()
                                    } else {
                                        String::new()
                                    };
                                    on_event(WorkerEvent::PageRendered {
                                        doc_id,
                                        page,
                                        zoom_bucket,
                                        request_id,
                                        image,
                                        page_text,
                                        slide_notes,
                                    });
                                }
                                Err(e) => on_event(WorkerEvent::PageRenderFailed {
                                    doc_id,
                                    page,
                                    zoom_bucket,
                                    error: e.to_string(),
                                }),
                            }
                        }
                        WorkerJob::RenderThumbnail { path, max_side } => {
                            let lower = path.to_ascii_lowercase();
                            let image = if lower.ends_with(".pptx")
                                || lower.ends_with(".pptm")
                                || lower.ends_with(".ppsx")
                            {
                                crate::deck_session::DeckSession::open(&path, None)
                                    .and_then(|ds| {
                                        let pres = ds.pres();
                                        let (sw, sh) = (
                                            pres.slide_size.width as f32,
                                            pres.slide_size.height as f32,
                                        );
                                        let scale = (max_side as f32 / sw.max(sh).max(1.0))
                                            .clamp(0.15, 2.0);
                                        crate::deck_session::render_slide_rotated(&pres, 0, scale, 0)
                                    })
                                    .ok()
                                    .or_else(|| engine.thumbnail(&path, max_side).ok())
                            } else if lower.ends_with(".md")
                                || lower.ends_with(".markdown")
                                || lower.ends_with(".txt")
                            {
                                crate::render_util::render_text_thumbnail(&path, max_side)
                                    .or_else(|| engine.thumbnail(&path, max_side).ok())
                            } else {
                                engine.thumbnail(&path, max_side).ok()
                            };
                            if let Some(image) = image {
                                on_event(WorkerEvent::ThumbnailReady { path, image });
                            }
                        }
                        WorkerJob::LoadSheet {
                            doc_id,
                            sheet,
                            row0,
                            rows,
                            col0,
                            cols,
                        } => {
                            let Ok(all_sheets) = engine.sheets(doc_id) else {
                                continue;
                            };
                            let Some(info) = all_sheets.get(sheet as usize).cloned() else {
                                continue;
                            };
                            // Fetch column widths across used columns (fast, capped at 512 cols)
                            // and ONLY the visible cell viewport slice so 10,000+ row files render instantly.
                            let total_cols = info.cols.clamp(26, 512);
                            let total_rows = info.rows.max(100);
                            let vis_rows = rows.clamp(40, 80).min(total_rows);
                            let vis_cols = cols.clamp(16, 48).min(total_cols);
                            let safe_r0 = row0.min(total_rows.saturating_sub(vis_rows));
                            let safe_c0 = col0.min(total_cols.saturating_sub(vis_cols));
                            let col_widths_pt = engine
                                .sheet_axes_range(doc_id, sheet, 0, 1, 0, total_cols)
                                .map(|a| a.col_widths)
                                .unwrap_or_else(|_| vec![48.0; total_cols as usize]);
                            let cells = engine
                                .sheet_cells_range(doc_id, sheet, safe_r0, vis_rows, safe_c0, vis_cols)
                                .unwrap_or_default();
                            on_event(WorkerEvent::SheetLoaded {
                                doc_id,
                                sheet,
                                info,
                                col_widths_pt,
                                cells,
                            });
                        }
                        WorkerJob::Search {
                            doc_id,
                            kind,
                            sheet,
                            page_count,
                            query,
                            case_sensitive,
                        } => {
                            if kind == DocumentKind::Sheets {
                                let hits = engine
                                    .sheet_find(doc_id, sheet, &query, case_sensitive, 500)
                                    .unwrap_or_default();
                                on_event(WorkerEvent::SheetSearchFinished {
                                    doc_id,
                                    sheet,
                                    query,
                                    hits,
                                });
                            } else {
                                let hits = engine
                                    .find_all(doc_id, page_count, &query, case_sensitive, false)
                                    .unwrap_or_default();
                                on_event(WorkerEvent::SearchFinished {
                                    doc_id,
                                    query,
                                    hits,
                                });
                            }
                        }
                        WorkerJob::RunSave {
                            doc_id,
                            kind,
                            path,
                            save_as,
                        } => {
                            run_save(&engine, &worker_decks, doc_id, kind, &path, save_as, &on_event);
                        }
                        WorkerJob::RunExport {
                            doc_id,
                            kind,
                            format,
                            out_path,
                        } => {
                            run_export(&engine, &worker_decks, doc_id, kind, &format, &out_path, &on_event);
                        }
                        WorkerJob::RefreshDocState {
                            doc_id,
                            page,
                            scale,
                            zoom_bucket,
                            request_id,
                            rotation_deg,
                        } => {
                            if let Ok(info) = engine.document(doc_id) {
                                let outline = engine.outline(doc_id).unwrap_or_default();
                                let comments = engine.comments(doc_id).unwrap_or_default();
                                let kind = info.kind;
                                on_event(WorkerEvent::DocRefreshed {
                                    info,
                                    outline,
                                    comments,
                                });
                                if kind != DocumentKind::Sheets {
                                    if let Ok(raw_image) = engine.render_page(doc_id, page, scale) {
                                        let mut image = if rotation_deg != 0 {
                                            crate::render_util::rotate_rendered_image(raw_image, rotation_deg)
                                        } else {
                                            raw_image
                                        };
                                        if kind == DocumentKind::Pdf && worker_invert.load(Ordering::Acquire) {
                                            invert_pdf_rgba(&mut image);
                                        }
                                        let page_text =
                                            engine.page_text(doc_id, page).unwrap_or_default();
                                        let slide_notes = if kind == DocumentKind::Slides {
                                            engine.slide_notes(doc_id, page).unwrap_or_default()
                                        } else {
                                            String::new()
                                        };
                                        on_event(WorkerEvent::PageRendered {
                                            doc_id,
                                            page,
                                            zoom_bucket,
                                            request_id,
                                            image,
                                            page_text,
                                            slide_notes,
                                        });
                                    }
                                }
                            }
                        }
                    }
                }
            })
        {
            log::error!("Failed to spawn {APP_ID}-worker thread: {e}");
        }

        Self {
            tx,
            render_epoch,
            invert_pdf_pages,
            deck_map,
        }
    }

    pub fn set_invert_pdf_pages(&self, enabled: bool) {
        self.invert_pdf_pages.store(enabled, Ordering::Release);
    }

    pub fn set_deck_pres(&self, doc_id: u64, pres: Option<Arc<Presentation>>) {
        if let Ok(mut map) = self.deck_map.lock() {
            match pres {
                Some(p) => {
                    map.insert(doc_id, p);
                }
                None => {
                    map.remove(&doc_id);
                }
            }
        }
    }

    pub fn bump_render_epoch(&self) -> u64 {
        self.render_epoch.fetch_add(1, Ordering::Relaxed) + 1
    }

    pub fn current_render_epoch(&self) -> u64 {
        self.render_epoch.load(Ordering::Relaxed)
    }

    pub fn send(&self, job: WorkerJob) {
        let _ = self.tx.send(job);
    }
}

fn invert_pdf_rgba(image: &mut RenderedImage) {
    // Luminance-preserving inversion mapped into comfortable dark-paper range #1A1D24..#EAECEF
    // (premultiplied-alpha safe so semi-transparent pixels stay valid).
    for px in image.rgba.chunks_exact_mut(4) {
        let a = u32::from(px[3]);
        if a == 0 {
            continue;
        }
        let r = u32::from(px[0]).min(a);
        let g = u32::from(px[1]).min(a);
        let b = u32::from(px[2]).min(a);
        px[0] = ((26 * a + (a - r) * (234 - 26) + 127) / 255) as u8;
        px[1] = ((29 * a + (a - g) * (236 - 29) + 127) / 255) as u8;
        px[2] = ((36 * a + (a - b) * (239 - 36) + 127) / 255) as u8;
    }
}

fn format_fs_error(path: &str, err: &str) -> String {
    let lower = err.to_ascii_lowercase();
    if lower.contains("permission denied") || lower.contains("os error 13") || lower.contains("read-only") {
        let dir = std::path::Path::new(path)
            .parent()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| path.to_string());
        format!("Cannot write to {dir} (read-only or permission denied). Choose another folder via Save As.")
    } else {
        err.to_string()
    }
}

fn run_save(
    engine: &Arc<EngineBridge>,
    decks: &Arc<Mutex<HashMap<u64, Arc<Presentation>>>>,
    doc_id: u64,
    kind: DocumentKind,
    path: &str,
    save_as: bool,
    on_event: &Arc<impl Fn(WorkerEvent) + Send + Sync + 'static>,
) {
    let res = match kind {
        DocumentKind::Pdf => engine
            .save_pdf(doc_id, if save_as { Some(path) } else { None })
            .map(|_| ()),
        DocumentKind::Word | DocumentKind::Sheets => engine.save_office(doc_id, path),
        DocumentKind::Slides => {
            let deck_pres = decks.lock().ok().and_then(|m| m.get(&doc_id).cloned());
            if let Some(pres) = deck_pres {
                deckcraft_pptx::export(&pres)
                    .map_err(|e| MobileError::Command(e.to_string()))
                    .and_then(|bytes| {
                        std::fs::write(path, bytes).map_err(|e| MobileError::Command(e.to_string()))
                    })
            } else {
                engine.export_office(doc_id, "pptx", path)
            }
        }
    };
    match res {
        Ok(()) => on_event(WorkerEvent::Saved {
            doc_id,
            path: path.to_string(),
            message: format!("Saved {}", file_name(path)),
        }),
        Err(e) => on_event(WorkerEvent::Error {
            message: format!("Save failed: {}", format_fs_error(path, &e.to_string())),
        }),
    }
}

fn run_export(
    engine: &Arc<EngineBridge>,
    decks: &Arc<Mutex<HashMap<u64, Arc<Presentation>>>>,
    doc_id: u64,
    kind: DocumentKind,
    format: &str,
    out_path: &str,
    on_event: &Arc<impl Fn(WorkerEvent) + Send + Sync + 'static>,
) {
    let write_text_file = |content: String| -> Result<(), MobileError> {
        let p = std::path::Path::new(out_path);
        if p.is_dir() {
            return Err(MobileError::Command("Selected path is a folder, not a file".into()));
        }
        if let Some(parent) = p.parent().filter(|d| !d.as_os_str().is_empty()) {
            let _ = std::fs::create_dir_all(parent);
        }
        std::fs::write(p, content).map_err(|e| MobileError::Command(e.to_string()))
    };

    let res = match kind {
        DocumentKind::Pdf => match format {
            "md" | "markdown" => engine.export_highlights(doc_id, true, true).and_then(|s| {
                if s.trim().is_empty() {
                    write_text_file("# Highlights & Notes\n\nNo highlights or annotations yet.\n".into())
                } else {
                    write_text_file(s)
                }
            }),
            "txt" => engine.export_pdf_text(doc_id, None).and_then(write_text_file),
            _ => engine.save_pdf(doc_id, Some(out_path)).map(|_| ()),
        },
        DocumentKind::Slides if format == "pdf" => {
            let deck_pres = decks.lock().ok().and_then(|m| m.get(&doc_id).cloned());
            if let Some(pres) = deck_pres {
                deckcraft_pdf::export(&pres, &deckcraft_pdf::PdfOptions::default())
                    .map_err(|e| MobileError::Command(e.to_string()))
                    .and_then(|bytes| {
                        std::fs::write(out_path, bytes)
                            .map_err(|e| MobileError::Command(e.to_string()))
                    })
            } else {
                engine.export_office(doc_id, format, out_path)
            }
        }
        _ => engine.export_office(doc_id, format, out_path),
    };
    match res {
        Ok(()) => on_event(WorkerEvent::Exported {
            path: out_path.to_string(),
            message: format!("Exported {}", file_name(out_path)),
        }),
        Err(e) => on_event(WorkerEvent::Error {
            message: format!("Export failed: {}", format_fs_error(out_path, &e.to_string())),
        }),
    }
}

pub fn run_tool_job(
    engine: &EngineBridge,
    opts: &ToolRunOptions,
    dest_path: &str,
) -> Result<String, MobileError> {
    let first = opts
        .paths
        .first()
        .map(String::as_str)
        .ok_or_else(|| MobileError::Command("Select an input file first".into()))?;
    match opts.kind {
        ToolKind::MergePdfs => {
            if opts.paths.len() < 2 {
                return Err(MobileError::Command("Select at least two PDFs to merge".into()));
            }
            engine.combine_pdfs(&opts.paths, dest_path)?;
            Ok(format!("Merged {} PDFs", opts.paths.len()))
        }
        ToolKind::SplitPdf => {
            engine.split_pdf_file(first, opts.split_every.max(1), dest_path)?;
            Ok(format!("Split PDF saved to {}", file_name(dest_path)))
        }
        ToolKind::ImagesToPdf => {
            engine.images_to_pdf(&opts.paths, opts.image_dpi, dest_path)?;
            Ok(format!("Created PDF from {} image(s)", opts.paths.len()))
        }
        ToolKind::OfficeToPdf => {
            engine.office_to_pdf(first, dest_path)?;
            Ok(format!("Exported {} to PDF", file_name(first)))
        }
        ToolKind::ProtectPdf => {
            engine.protect_pdf(first, dest_path, &opts.open_password)?;
            Ok(format!("Protected {}", file_name(dest_path)))
        }
        ToolKind::UnlockPdf => {
            engine
                .unlock_pdf(
                    first,
                    Some(opts.open_password.as_str()),
                    Some(opts.owner_password.as_str()),
                    dest_path,
                )
                .map_err(|e| MobileError::Command(e.to_string()))?;
            Ok(format!("Unlocked {}", file_name(dest_path)))
        }
        ToolKind::RotateExtractPdf => {
            engine.rotate_extract_pdf(
                first,
                &opts.page_spec,
                opts.rotate_deg,
                opts.rotate_extract_mode,
                dest_path,
            )?;
            let verb = match opts.rotate_extract_mode {
                1 => "Extracted pages to",
                2 => "Rotated & extracted to",
                _ => "Rotated pages to",
            };
            Ok(format!("{verb} {}", file_name(dest_path)))
        }
    }
}

fn file_name(path: &str) -> String {
    std::path::Path::new(path)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string())
}

/// Downsamples `src` by `factor` and runs a 3-pass separable box blur (smooth Gaussian
/// approximation) on the worker thread so modal backdrops stay fast and silky.
pub(crate) fn blur_rgba_downsampled(src: &RenderedImage, factor: usize, radius: usize) -> RenderedImage {
    let f = factor.max(1);
    let sw = src.width as usize;
    let sh = src.height as usize;
    let dw = (sw / f).max(1);
    let dh = (sh / f).max(1);
    let expected = sw.checked_mul(sh).and_then(|px| px.checked_mul(4));
    let out_len = dw.checked_mul(dh).and_then(|px| px.checked_mul(4));
    let (Some(expected), Some(out_len)) = (expected, out_len) else {
        return RenderedImage {
            width: 1,
            height: 1,
            rgba: vec![0, 0, 0, 0],
        };
    };
    if sw == 0 || sh == 0 || src.rgba.len() < expected {
        return RenderedImage {
            width: 1,
            height: 1,
            rgba: vec![0, 0, 0, 0],
        };
    }

    let mut cur = vec![0u8; out_len];
    for y in 0..dh {
        let sy = (y * f).min(sh - 1);
        for x in 0..dw {
            let sx = (x * f).min(sw - 1);
            let si = (sy * sw + sx) * 4;
            let di = (y * dw + x) * 4;
            cur[di..di + 4].copy_from_slice(&src.rgba[si..si + 4]);
        }
    }

    let mut tmp = vec![0u8; out_len];
    let r = radius.max(1).min(dw.max(dh));
    for _ in 0..3 {
        // Horizontal pass
        for y in 0..dh {
            let row = y * dw;
            for x in 0..dw {
                let x0 = x.saturating_sub(r);
                let x1 = (x + r).min(dw - 1);
                let mut acc = [0u32; 4];
                let count = (x1 - x0 + 1) as u32;
                for xx in x0..=x1 {
                    let i = (row + xx) * 4;
                    acc[0] += u32::from(cur[i]);
                    acc[1] += u32::from(cur[i + 1]);
                    acc[2] += u32::from(cur[i + 2]);
                    acc[3] += u32::from(cur[i + 3]);
                }
                let oi = (row + x) * 4;
                tmp[oi] = (acc[0] / count) as u8;
                tmp[oi + 1] = (acc[1] / count) as u8;
                tmp[oi + 2] = (acc[2] / count) as u8;
                tmp[oi + 3] = 255;
            }
        }
        // Vertical pass
        for x in 0..dw {
            for y in 0..dh {
                let y0 = y.saturating_sub(r);
                let y1 = (y + r).min(dh - 1);
                let mut acc = [0u32; 4];
                let count = (y1 - y0 + 1) as u32;
                for yy in y0..=y1 {
                    let i = (yy * dw + x) * 4;
                    acc[0] += u32::from(tmp[i]);
                    acc[1] += u32::from(tmp[i + 1]);
                    acc[2] += u32::from(tmp[i + 2]);
                    acc[3] += u32::from(tmp[i + 3]);
                }
                let oi = (y * dw + x) * 4;
                cur[oi] = (acc[0] / count) as u8;
                cur[oi + 1] = (acc[1] / count) as u8;
                cur[oi + 2] = (acc[2] / count) as u8;
                cur[oi + 3] = 255;
            }
        }
    }

    RenderedImage {
        width: dw as u32,
        height: dh as u32,
        rgba: cur,
    }
}
